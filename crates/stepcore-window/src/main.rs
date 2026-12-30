//! StepCore desktop window host (gfx2d profile): winit window + softbuffer
//! presentation of the software renderer (`stepcore-gfx`).
//!
//! Usage: stepcore-window <app-dir|module.wasm> [--sandbox DIR] [--size WxH]
//!
//! Events: 60 Hz virtual ticks (IN_TICK dt=16), keyboard → IN_KEY (arrows,
//! Enter, Esc, Backspace, Tab, Delete, Home/End/PageUp/PageDown, Space,
//! printable characters), pointer → IN_POINTER (move / down / up / wheel),
//! window close → process stops.
//! This host is the only crate in the workspace with external dependencies
//! (winit + softbuffer, desktop GUI only); the runtime, interpreter, ABI and
//! renderer stay dependency-free.

use std::cell::RefCell;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use stepcore_abi::gfx::GfxCmd;
use stepcore_abi::{key as keycodes, Manifest};
use stepcore_gfx::Renderer;
use stepcore_rt::{GfxSink, HostConfig, Runtime, RuntimeOpts};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

struct App {
    manifest: Manifest,
    wasm: Vec<u8>,
    sandbox: PathBuf,
    width: u32,
    height: u32,
    runtime: Option<Runtime>,
    renderer: Rc<RefCell<Renderer>>,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    drawn_presents: u64,
    next_tick: Instant,
    finished: bool,
    cursor: (i32, i32),
    buttons: u8,
}

struct WindowGfx {
    renderer: Rc<RefCell<Renderer>>,
}

impl GfxSink for WindowGfx {
    fn create_texture(&mut self, handle: u32, w: u16, h: u16, rgba: &[u8]) -> Result<(), String> {
        self.renderer
            .borrow_mut()
            .create_texture(handle, w, h, rgba)
    }
    fn destroy_texture(&mut self, handle: u32) {
        self.renderer.borrow_mut().destroy_texture(handle);
    }
    fn draw_frame(&mut self, cmds: &[GfxCmd], _now_ms: u64) -> Result<bool, String> {
        Ok(self.renderer.borrow_mut().draw_cmds(cmds)?.presented)
    }
    fn draw_packet(&mut self, payload: &[u8], _now_ms: u64) -> Result<bool, String> {
        Ok(self.renderer.borrow_mut().draw_packet(payload)?.presented)
    }
    fn size(&self) -> (u32, u32) {
        let r = self.renderer.borrow();
        (r.width(), r.height())
    }
}

fn load_app(path: &str) -> Result<(Manifest, Vec<u8>), String> {
    let p = Path::new(path);
    let (manifest_path, base, wasm_override) = if p.is_dir() {
        (p.join("manifest.json"), p.to_path_buf(), None)
    } else if p.extension().map(|e| e == "wasm").unwrap_or(false) {
        let dir = p.parent().unwrap_or(Path::new(".")).to_path_buf();
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
        let c1 = dir.join(format!("{}.manifest.json", stem));
        let c2 = dir.join("manifest.json");
        (
            if c1.exists() { c1 } else { c2 },
            dir,
            Some(p.to_path_buf()),
        )
    } else {
        return Err(format!("app path '{}' is not a directory or .wasm", path));
    };
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("cannot read {}: {}", manifest_path.display(), e))?;
    let manifest = Manifest::parse_json(&text).map_err(|e| e.to_string())?;
    manifest.validate().map_err(|e| e.to_string())?;
    let wasm_path = wasm_override.unwrap_or_else(|| base.join(&manifest.entry));
    let wasm =
        fs::read(&wasm_path).map_err(|e| format!("cannot read {}: {}", wasm_path.display(), e))?;
    Ok((manifest, wasm))
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("bad size '{}' (expected WxH)", s))?;
    let w: u32 = w.parse().map_err(|_| "bad width".to_string())?;
    let h: u32 = h.parse().map_err(|_| "bad height".to_string())?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return Err(format!("size {}x{} out of range", w, h));
    }
    Ok((w, h))
}

fn key_to_code(key: &Key) -> Option<u32> {
    match key {
        Key::Named(NamedKey::Escape) => Some(keycodes::ESC),
        Key::Named(NamedKey::Enter) => Some(keycodes::ENTER),
        Key::Named(NamedKey::Backspace) => Some(keycodes::BACKSPACE),
        Key::Named(NamedKey::Tab) => Some(keycodes::TAB),
        Key::Named(NamedKey::ArrowUp) => Some(keycodes::UP),
        Key::Named(NamedKey::ArrowDown) => Some(keycodes::DOWN),
        Key::Named(NamedKey::ArrowLeft) => Some(keycodes::LEFT),
        Key::Named(NamedKey::ArrowRight) => Some(keycodes::RIGHT),
        Key::Named(NamedKey::Delete) => Some(keycodes::DEL),
        Key::Named(NamedKey::Home) => Some(keycodes::HOME),
        Key::Named(NamedKey::End) => Some(keycodes::END),
        Key::Named(NamedKey::PageUp) => Some(keycodes::PGUP),
        Key::Named(NamedKey::PageDown) => Some(keycodes::PGDN),
        Key::Named(NamedKey::Space) => Some(' ' as u32),
        Key::Character(s) => s.chars().next().map(|c| c as u32),
        _ => None,
    }
}

impl App {
    fn ensure_runtime(&mut self) {
        if self.runtime.is_some() {
            return;
        }
        let mut opts = RuntimeOpts::new(self.sandbox.clone());
        opts.args = vec![self.manifest.name.clone()];
        opts.host = HostConfig::default();
        match Runtime::new(&self.manifest, &self.wasm, opts) {
            Ok(mut rt) => {
                rt.attach_gfx(Box::new(WindowGfx {
                    renderer: self.renderer.clone(),
                }));
                rt.boot();
                rt.pump();
                self.runtime = Some(rt);
            }
            Err(e) => {
                eprintln!(
                    "stepcore-window: cannot start {}: {}",
                    self.manifest.name, e
                );
                self.finished = true;
            }
        }
    }

    fn run_pump(&mut self) {
        if let Some(rt) = self.runtime.as_mut() {
            let _ = rt.pump();
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if now < self.next_tick {
            return;
        }
        self.next_tick = now + Duration::from_millis(16);
        if let Some(rt) = self.runtime.as_mut() {
            rt.advance_tick(16);
            let _ = rt.pump();
        }
    }

    fn key(&mut self, code: u32) {
        if let Some(rt) = self.runtime.as_mut() {
            rt.push_key(code, 0);
            let _ = rt.pump();
        }
    }

    /// Send an IN_POINTER frame (event, current cursor, held buttons, wheel deltas).
    fn pointer(&mut self, event: u8, dx: i32, dy: i32) {
        let (x, y) = self.cursor;
        let buttons = self.buttons;
        if let Some(rt) = self.runtime.as_mut() {
            rt.push_pointer(event, buttons, x, y, dx, dy);
            let _ = rt.pump();
        }
    }

    fn draw_present(&mut self) {
        let presents = self.renderer.borrow().frames_presented();
        if presents == self.drawn_presents {
            return;
        }
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let (fb_w, fb_h) = {
            let r = self.renderer.borrow();
            let fb = match r.last_presented() {
                Some(f) => f,
                None => return,
            };
            (fb.width, fb.height)
        };
        let w = NonZeroU32::new(fb_w.max(1)).unwrap();
        let h = NonZeroU32::new(fb_h.max(1)).unwrap();
        if let Err(e) = surface.resize(w, h) {
            eprintln!("stepcore-window: resize failed: {}", e);
            return;
        }
        let mut buffer = match surface.buffer_mut() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("stepcore-window: buffer failed: {}", e);
                return;
            }
        };
        // Copy pixels straight from the renderer's presented buffer (no clone).
        let r = self.renderer.borrow();
        let fb = match r.last_presented() {
            Some(f) => f,
            None => return,
        };
        let n = buffer.len().min((fb.rgba.len() / 4) as usize);
        for i in 0..n {
            let r = fb.rgba[i * 4] as u32;
            let g = fb.rgba[i * 4 + 1] as u32;
            let b = fb.rgba[i * 4 + 2] as u32;
            buffer[i] = (r << 16) | (g << 8) | b;
        }
        if let Err(e) = buffer.present() {
            eprintln!("stepcore-window: present failed: {}", e);
            return;
        }
        self.drawn_presents = presents;
    }

    fn maybe_exit(&mut self, event_loop: &ActiveEventLoop) {
        let done = self
            .runtime
            .as_ref()
            .map(|rt| rt.is_done())
            .unwrap_or(false)
            || self.finished;
        if done {
            self.finished = true;
            event_loop.exit();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!("StepCore — {}", self.manifest.name))
            .with_inner_size(LogicalSize::new(self.width, self.height))
            .with_resizable(false);
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("stepcore-window: cannot create window: {}", e);
                self.finished = true;
                event_loop.exit();
                return;
            }
        };
        let ctx = match softbuffer::Context::new(window.clone()) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("stepcore-window: softbuffer context failed: {}", e);
                self.finished = true;
                event_loop.exit();
                return;
            }
        };
        let surface = match softbuffer::Surface::new(&ctx, window.clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("stepcore-window: softbuffer surface failed: {}", e);
                self.finished = true;
                event_loop.exit();
                return;
            }
        };
        self.window = Some(window);
        self.surface = Some(surface);
        self.ensure_runtime();
        self.run_pump();
        self.draw_present();
        if let Some(w) = &self.window {
            w.request_redraw();
        }
        self.maybe_exit(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        repeat,
                        ..
                    },
                ..
            } => {
                if repeat {
                    return;
                }
                if let Some(code) = key_to_code(&logical_key) {
                    self.key(code);
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                self.maybe_exit(event_loop);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x.round() as i32, position.y.round() as i32);
                if self.cursor != (x, y) {
                    self.cursor = (x, y);
                    self.pointer(stepcore_abi::pointer::MOVE, 0, 0);
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                self.maybe_exit(event_loop);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let bit = match button {
                    winit::event::MouseButton::Left => stepcore_abi::pointer::BUTTON_LEFT,
                    winit::event::MouseButton::Right => stepcore_abi::pointer::BUTTON_RIGHT,
                    winit::event::MouseButton::Middle => stepcore_abi::pointer::BUTTON_MIDDLE,
                    _ => 0,
                };
                if bit != 0 {
                    let ev = match state {
                        ElementState::Pressed => {
                            self.buttons |= bit;
                            stepcore_abi::pointer::DOWN
                        }
                        ElementState::Released => {
                            self.buttons &= !bit;
                            stepcore_abi::pointer::UP
                        }
                    };
                    self.pointer(ev, 0, 0);
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                self.maybe_exit(event_loop);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => {
                        (x.round() as i32 * 60, y.round() as i32 * 60)
                    }
                    winit::event::MouseScrollDelta::PixelDelta(p) => {
                        (p.x.round() as i32, p.y.round() as i32)
                    }
                };
                self.pointer(stepcore_abi::pointer::WHEEL, dx, dy);
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
                self.maybe_exit(event_loop);
            }
            WindowEvent::RedrawRequested => {
                self.tick();
                self.run_pump();
                self.draw_present();
                self.maybe_exit(event_loop);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.tick();
        self.run_pump();
        self.draw_present();
        self.maybe_exit(event_loop);
        if !self.finished {
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_tick));
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut app_path: Option<String> = None;
    let mut sandbox: Option<String> = None;
    let mut width: u32 = 640;
    let mut height: u32 = 480;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--sandbox" => {
                i += 1;
                sandbox = args.get(i).cloned();
            }
            "--size" => {
                i += 1;
                match args.get(i).map(|s| parse_size(s)) {
                    Some(Ok((w, h))) => {
                        width = w;
                        height = h;
                    }
                    Some(Err(e)) => {
                        eprintln!("stepcore-window: {}", e);
                        std::process::exit(2);
                    }
                    None => {
                        eprintln!("stepcore-window: --size needs WxH");
                        std::process::exit(2);
                    }
                }
            }
            "--help" | "-h" => {
                println!(
                    "usage: stepcore-window <app-dir|module.wasm> [--sandbox DIR] [--size WxH]"
                );
                return;
            }
            s if s.starts_with("--") => {
                eprintln!("stepcore-window: unknown flag {}", s);
                std::process::exit(2);
            }
            s => app_path = Some(s.to_string()),
        }
        i += 1;
    }
    let app_path = match app_path {
        Some(p) => p,
        None => {
            eprintln!("usage: stepcore-window <app-dir|module.wasm> [--sandbox DIR] [--size WxH]");
            std::process::exit(2);
        }
    };
    let (manifest, wasm) = match load_app(&app_path) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("stepcore-window: {}", e);
            std::process::exit(2);
        }
    };
    let sandbox = sandbox
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let _ = fs::create_dir_all(&sandbox);

    let renderer = Rc::new(RefCell::new(Renderer::new(width, height)));
    let mut app = App {
        manifest,
        wasm,
        sandbox,
        width,
        height,
        runtime: None,
        renderer,
        window: None,
        surface: None,
        drawn_presents: 0,
        next_tick: Instant::now() + Duration::from_millis(16),
        finished: false,
        cursor: (0, 0),
        buttons: 0,
    };

    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("stepcore-window: cannot create event loop: {}", e);
            std::process::exit(2);
        }
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("stepcore-window: event loop failed: {}", e);
        std::process::exit(2);
    }

    let frames = app.renderer.borrow().frames_presented();
    match app.runtime.as_ref() {
        Some(rt) => {
            println!(
                "stepcore-window: {} exit={:?} fault={:?} frames_presented={}",
                app.manifest.name, rt.exit_code, rt.fault, frames
            );
            if rt.fault.is_some() {
                std::process::exit(2);
            }
        }
        None => {
            println!(
                "stepcore-window: {} (no runtime started) frames_presented={}",
                app.manifest.name, frames
            );
        }
    }
}
