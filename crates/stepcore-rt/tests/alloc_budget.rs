//! Allocation budget regression test: the step-core hot path must not allocate
//! per step once the runtime's warm-up buffers are in place (map §11 target
//! "0 host allocations per step after warm-up").
//!
//! Uses a counting global allocator in this test binary only.
//!
//! One documented exception: a host *filesystem effect* costs transient
//! allocations inside `std::fs` itself (path → UTF-16 on Windows, path →
//! CString on Unix, done by std on every fs call). That is the OS-call, not
//! the runtime hot path; `hello_step_fs_effect_is_bounded` pins that bound.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use stepcore_abi::Manifest;
use stepcore_rt::{Runtime, RuntimeOpts};

static ALLOCS: AtomicU64 = AtomicU64::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.alloc_zeroed(layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs() -> u64 {
    ALLOCS.load(Ordering::Relaxed)
}

/// The counting allocator is process-wide: tests in this binary run one at a
/// time so their windows do not overlap.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn tmp_sandbox(tag: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("stepcore-alloc-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn hello_runtime(sb: &std::path::Path) -> Runtime {
    let wasm = include_bytes!("../../../dist/hello-step.wasm");
    let manifest_text = include_str!("../../../dist/hello-step.manifest.json");
    let m = Manifest::parse_json(manifest_text).unwrap();
    Runtime::new(&m, wasm, RuntimeOpts::new(sb)).unwrap()
}

/// Sink backed by the real software renderer (the same wiring as the CLI and
/// window host): if the renderer allocates per frame, the budget test sees it.
struct RealGfx {
    r: stepcore_gfx::Renderer,
}

impl RealGfx {
    fn new(w: u32, h: u32) -> RealGfx {
        RealGfx {
            r: stepcore_gfx::Renderer::new(w, h),
        }
    }
}

impl stepcore_rt::GfxSink for RealGfx {
    fn create_texture(&mut self, h: u32, w: u16, h2: u16, rgba: &[u8]) -> Result<(), String> {
        self.r.create_texture(h, w, h2, rgba)
    }
    fn destroy_texture(&mut self, h: u32) {
        self.r.destroy_texture(h);
    }
    fn draw_frame(
        &mut self,
        cmds: &[stepcore_abi::gfx::GfxCmd],
        _now_ms: u64,
    ) -> Result<bool, String> {
        Ok(self.r.draw_cmds(cmds)?.presented)
    }
    fn draw_packet(&mut self, payload: &[u8], _now_ms: u64) -> Result<bool, String> {
        Ok(self.r.draw_packet(payload)?.presented)
    }
    fn size(&self) -> (u32, u32) {
        (self.r.width(), self.r.height())
    }
}

/// LOG-only inputs (keys, text): the full step path — push input, deliver,
/// run `step`, read state/effects, validate + record trace, parse effects,
/// append log lines — must not allocate.
#[test]
fn hello_step_zero_host_allocs_per_step() {
    let _serial = serial();
    let sb = tmp_sandbox("hello");
    let mut rt = hello_runtime(&sb);
    rt.boot();
    rt.pump();
    for i in 0..3 {
        rt.push_key('a' as u32, 0);
        if i % 2 == 0 {
            rt.pump();
        }
    }
    let a0 = allocs();
    let mut steps = 0u64;
    for i in 0..40 {
        if i % 2 == 0 {
            rt.push_key('a' as u32, 0);
        } else {
            rt.push_text("hi");
        }
        rt.pump();
        steps += 1;
    }
    let used = allocs() - a0;
    println!(
        "hello-step (log-only): {} allocs over {} steps ({:.3}/step), steps_run={}, logs={}, effects={}",
        used,
        steps,
        used as f64 / steps as f64,
        rt.steps,
        rt.host.logs.len(),
        rt.host.effects_count
    );
    assert_eq!(rt.fault, None);
    assert_eq!(used, 0, "hot path must not allocate per step");
    let _ = std::fs::remove_dir_all(&sb);
}

/// A tick emits LOG + async FS_WRITE: the runtime path stays allocation-free,
/// the only allocations are `std::fs` path conversions for the write syscall.
#[test]
fn hello_step_fs_effect_is_bounded() {
    let _serial = serial();
    let sb = tmp_sandbox("hellofs");
    let mut rt = hello_runtime(&sb);
    rt.boot();
    rt.pump();
    for _ in 0..3 {
        rt.advance_tick(16);
        rt.pump();
    }
    let ticks = 20;
    let a0 = allocs();
    for _ in 0..ticks {
        rt.advance_tick(16);
        rt.pump();
    }
    let used = allocs() - a0;
    let per_tick = used as f64 / ticks as f64;
    println!(
        "hello-step (tick + FS_WRITE): {} allocs over {} ticks ({:.3}/tick)",
        used, ticks, per_tick
    );
    assert_eq!(rt.fault, None);
    assert!(
        used <= ticks * 3,
        "at most 3 transient std::fs path allocations per FS_WRITE, got {} over {} ticks",
        used,
        ticks
    );
    let _ = std::fs::remove_dir_all(&sb);
}

/// gfx2d app (no filesystem effects): frames are streamed to the sink from
/// borrowed bytes, the trace copies into its arena — zero allocations per step.
#[test]
fn breakout_gfx_zero_host_allocs_per_step() {
    let _serial = serial();
    let wasm = include_bytes!("../../../dist/breakout.wasm");
    let manifest_text = include_str!("../../../dist/breakout.manifest.json");
    let m = Manifest::parse_json(manifest_text).unwrap();
    let sb = tmp_sandbox("breakout");
    let mut rt = Runtime::new(&m, wasm, RuntimeOpts::new(&sb)).unwrap();
    rt.attach_gfx(Box::new(RealGfx::new(640, 480)));
    rt.boot();
    rt.pump();
    for i in 0..3 {
        if i % 2 == 0 {
            rt.advance_tick(16);
        } else {
            rt.push_key(' ' as u32, 0);
        }
        rt.pump();
    }
    let a0 = allocs();
    let mut steps = 0u64;
    for i in 0..30 {
        if i % 3 == 0 {
            rt.advance_tick(16);
        } else if i % 3 == 1 {
            rt.push_key(0x110007, 0); // KEY_RIGHT
        } else {
            rt.push_key(' ' as u32, 0);
        }
        rt.pump();
        steps += 1;
    }
    let used = allocs() - a0;
    println!(
        "breakout (gfx2d): {} allocs over {} steps ({:.3}/step), steps_run={}",
        used,
        steps,
        used as f64 / steps as f64,
        rt.steps
    );
    assert_eq!(rt.fault, None);
    assert_eq!(used, 0, "gfx step hot path must not allocate per step");
    let _ = std::fs::remove_dir_all(&sb);
}

/// Texture-churn utility (mandel recomputes a 160x120 texture per key press and
/// re-uploads it under the same handle): buffer reuse in the payload pool and
/// the renderer makes repeated uploads allocation-free.
#[test]
fn mandel_texture_reupload_zero_host_allocs_per_step() {
    let _serial = serial();
    let wasm = include_bytes!("../../../dist/mandel.wasm");
    let manifest_text = include_str!("../../../dist/mandel.manifest.json");
    let m = Manifest::parse_json(manifest_text).unwrap();
    let sb = tmp_sandbox("mandel");
    let mut rt = Runtime::new(&m, wasm, RuntimeOpts::new(&sb)).unwrap();
    rt.attach_gfx(Box::new(RealGfx::new(640, 480)));
    rt.boot();
    rt.pump();
    // warm-up: boot + tick + first recompute (allocates the texture once)
    rt.advance_tick(16);
    rt.pump();
    rt.push_key(0x110007, 0); // KEY_RIGHT
    rt.pump();
    rt.push_key(0x110007, 0);
    rt.pump();
    let a0 = allocs();
    let mut steps = 0u64;
    for i in 0..12 {
        if i % 2 == 0 {
            rt.push_key(b'+' as u32, 0);
        } else {
            rt.advance_tick(16);
        }
        rt.pump();
        steps += 1;
    }
    let used = allocs() - a0;
    println!(
        "mandel (texture re-upload): {} allocs over {} steps ({:.3}/step), steps_run={}",
        used,
        steps,
        used as f64 / steps as f64,
        rt.steps
    );
    assert_eq!(rt.fault, None);
    // The only allowed allocation is an amortized growth of the trace arena
    // (~78 KB of effects recorded per recompute; the arena doubles).
    assert!(
        used <= 1,
        "texture re-upload must not allocate per step (got {} over {} steps)",
        used,
        steps
    );
    let _ = std::fs::remove_dir_all(&sb);
}
