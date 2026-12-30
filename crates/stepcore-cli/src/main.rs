//! stepcore CLI: headless host for StepCore modules (run, replay, budget, demo).

mod screen;
mod script;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use screen::Screen;
use script::{key_to_bytes, key_to_code, parse_script, Cmd};

use stepcore_abi::gfx::GfxCmd;
use stepcore_abi::{Manifest, Personality, TraceLog};
use stepcore_gfx::{Framebuffer, Renderer};
use stepcore_rt::host::LogBuf;
use stepcore_rt::{GfxSink, HostConfig, PumpOutcome, ReplayReport, Runtime, RuntimeOpts};

// ---- counting allocator (budget measurement) -------------------------------

static ALLOCS: AtomicU64 = AtomicU64::new(0);

struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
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
static GLOBAL: CountingAlloc = CountingAlloc;

fn allocs() -> u64 {
    ALLOCS.load(Ordering::Relaxed)
}

/// `--shot-every DIR`: dump every presented gfx frame as a PNG sequence
/// (`frame-00001.png`, ...), used by `tools/make_gif.py` to build docs GIFs.
static SHOT_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static SHOT_N: AtomicU64 = AtomicU64::new(0);

// ---- AOT cache / selection --------------------------------------------------

/// AOT selection: default = auto (use `<wasm dir>/aot/<stem>.<ext>` when its
/// metadata matches the wasm hash and transpiler version), `--aot FILE` =
/// explicit image, `--no-aot` (or `STEPCORE_AOT=0`) = interpreter only.
#[derive(Debug, Clone)]
enum AotMode {
    Auto,
    Explicit(String),
    Off,
}

static AOT_MODE: std::sync::OnceLock<AotMode> = std::sync::OnceLock::new();

fn aot_mode() -> AotMode {
    if let Some(m) = AOT_MODE.get() {
        return m.clone();
    }
    let off = std::env::var("STEPCORE_AOT")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "0" || v == "off" || v == "false" || v == "no"
        })
        .unwrap_or(false);
    if off {
        AotMode::Off
    } else {
        AotMode::Auto
    }
}

fn set_aot_mode(m: AotMode) {
    let _ = AOT_MODE.set(m);
}

#[cfg(target_os = "windows")]
fn aot_ext() -> &'static str {
    ".dll"
}
#[cfg(target_os = "macos")]
fn aot_ext() -> &'static str {
    ".dylib"
}
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn aot_ext() -> &'static str {
    ".so"
}

/// Metadata sidecar of a cached AOT image: `<image>.aot`.
fn aot_meta_path(img: &Path) -> PathBuf {
    let mut s = img.as_os_str().to_os_string();
    s.push(".aot");
    PathBuf::from(s)
}

fn aot_meta_text(wasm: &[u8]) -> String {
    format!(
        "# stepcore AOT cache metadata (image corresponds to this wasm)\nwasm_fnv1a64={}\nwasm_bytes={}\ntranspiler={}\n",
        stepcore_abi::hex64(stepcore_abi::digest64(wasm)),
        wasm.len(),
        stepcore_wasm::aot::AOT_VERSION
    )
}

fn write_aot_meta(img: &Path, wasm: &[u8]) -> Result<(), String> {
    fs::write(aot_meta_path(img), aot_meta_text(wasm))
        .map_err(|e| format!("cannot write metadata for {}: {}", img.display(), e))
}

/// True when `img` exists and its sidecar matches `wasm` (FNV-1a 64 hash and
/// length) and the current transpiler version.
fn aot_meta_valid(img: &Path, wasm: &[u8]) -> bool {
    if !img.is_file() {
        return false;
    }
    let meta = match fs::read_to_string(aot_meta_path(img)) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let (mut hash, mut bytes, mut ver) = (None::<String>, None::<usize>, None::<String>);
    for line in meta.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "wasm_fnv1a64" => hash = Some(v.trim().to_string()),
                "wasm_bytes" => bytes = v.trim().parse::<usize>().ok(),
                "transpiler" => ver = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    let hex = stepcore_abi::hex64(stepcore_abi::digest64(wasm));
    hash.as_deref() == Some(hex.as_str())
        && bytes == Some(wasm.len())
        && ver.as_deref() == Some(stepcore_wasm::aot::AOT_VERSION)
}

/// Resolve the AOT image to use for `app`, if any.
fn resolve_aot_for(app: &App) -> Option<String> {
    match aot_mode() {
        AotMode::Off => None,
        AotMode::Explicit(p) => Some(p),
        AotMode::Auto => {
            let dir = app.wasm_path.parent()?.join("aot");
            let stem = app.wasm_path.file_stem()?.to_str()?;
            let img = dir.join(format!("{}{}", stem, aot_ext()));
            if aot_meta_valid(&img, &app.wasm) {
                Some(img.to_string_lossy().into_owned())
            } else {
                None
            }
        }
    }
}

/// Headless gfx2d sink: a shared software renderer the CLI snapshots after the run.
struct HeadlessGfx {
    renderer: Rc<RefCell<Renderer>>,
}

impl GfxSink for HeadlessGfx {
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
        let mut r = self.renderer.borrow_mut();
        let presented = r.draw_packet(payload)?.presented;
        if presented {
            if let Some(dir) = SHOT_DIR.get() {
                let n = SHOT_N.fetch_add(1, Ordering::Relaxed) + 1;
                let fb = r.framebuffer();
                let png = stepcore_gfx::encode_png(fb.width, fb.height, &fb.rgba);
                let path = dir.join(format!("frame-{:05}.png", n));
                let _ = fs::write(&path, &png);
            }
        }
        Ok(presented)
    }
    fn size(&self) -> (u32, u32) {
        let r = self.renderer.borrow();
        (r.width(), r.height())
    }
}

fn parse_gfx_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("bad gfx size '{}' (expected WxH)", s))?;
    let w: u32 = w.parse().map_err(|_| format!("bad gfx width '{}'", w))?;
    let h: u32 = h.parse().map_err(|_| format!("bad gfx height '{}'", h))?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return Err(format!("gfx size {}x{} out of range (1..=4096)", w, h));
    }
    Ok((w, h))
}

fn write_png(path: &str, fb: &Framebuffer) -> Result<(), String> {
    let png = stepcore_gfx::encode_png(fb.width, fb.height, &fb.rgba);
    fs::write(path, &png).map_err(|e| format!("cannot write {}: {}", path, e))
}

// ---- app loading ------------------------------------------------------------

struct App {
    manifest: Manifest,
    wasm: Vec<u8>,
    /// Path of the module file the bytes came from (for the `aot/` cache lookup).
    wasm_path: PathBuf,
    #[allow(dead_code)]
    base_dir: PathBuf,
}

fn load_app(path: &str) -> Result<App, String> {
    let p = Path::new(path);
    let (manifest_path, base_dir, entry_override) = if p.is_dir() {
        (p.join("manifest.json"), p.to_path_buf(), None)
    } else if p.extension().map(|e| e == "wasm").unwrap_or(false) {
        let dir = p.parent().unwrap_or(Path::new(".")).to_path_buf();
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
        let cand1 = dir.join(format!("{}.manifest.json", stem));
        let cand2 = dir.join("manifest.json");
        let mp = if cand1.exists() { cand1 } else { cand2 };
        (mp, dir, Some(p.to_path_buf()))
    } else {
        return Err(format!(
            "app path '{}' is neither a directory nor a .wasm file",
            path
        ));
    };
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("cannot read {}: {}", manifest_path.display(), e))?;
    let manifest = Manifest::parse_json(&text)
        .map_err(|e| format!("manifest {}: {}", manifest_path.display(), e))?;
    manifest
        .validate()
        .map_err(|e| format!("manifest invalid: {}", e))?;
    let wasm_path = match entry_override {
        Some(p) => p,
        None => base_dir.join(&manifest.entry),
    };
    let wasm =
        fs::read(&wasm_path).map_err(|e| format!("cannot read {}: {}", wasm_path.display(), e))?;
    Ok(App {
        manifest,
        wasm,
        wasm_path,
        base_dir,
    })
}

// ---- scenario runner --------------------------------------------------------

#[derive(Debug, Clone)]
struct RunOut {
    exit: Option<i32>,
    fault: Option<String>,
    trace: TraceLog,
    logs: LogBuf,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    steps: u64,
    step_times_ns: Vec<u64>,
    effects: u64,
    allocs: u64,
    /// allocations counted inside steps after the 3-step warm-up, and how many
    /// steps that window covered (0 = run never reached the warm-up)
    steady_allocs: u64,
    steady_steps: u64,
    memory_peak_pages: u32,
    waiting_stdin: bool,
    screen: String,
    total_wall_ns: u128,
    gfx_enabled: bool,
    frames_presented: u64,
    presented: Option<Framebuffer>,
    /// "native" when the AOT image ran, "interp" for the Wasm interpreter.
    engine: &'static str,
    aot_lib: Option<String>,
}

fn run_script(
    app: &App,
    script_text: &str,
    sandbox: &Path,
    cfg: HostConfig,
    max_ops: Option<u64>,
    extra_args: &[String],
    print_logs: bool,
    gfx_size: Option<(u32, u32)>,
) -> Result<RunOut, String> {
    let cmds = parse_script(script_text)?;
    let tty_cols = cfg.tty_cols as usize;
    let tty_rows = cfg.tty_rows as usize;
    let mut args = vec![app.manifest.name.clone()];
    args.extend(extra_args.iter().cloned());
    for c in &cmds {
        if let Cmd::Arg(a) = c {
            args.push(a.clone());
        }
    }
    fs::create_dir_all(sandbox).map_err(|e| format!("sandbox {}: {}", sandbox.display(), e))?;
    let mut opts = RuntimeOpts::new(sandbox.to_path_buf());
    opts.args = args;
    opts.max_ops = max_ops;
    opts.host = cfg;
    let mut aot_lib = resolve_aot_for(app);
    opts.aot = aot_lib.clone();

    let t_wall = std::time::Instant::now();
    let mut rt = match Runtime::new(&app.manifest, &app.wasm, opts.clone()) {
        Ok(rt) => rt,
        Err(e) => {
            // An auto-picked image that fails to load (stale build, foreign
            // libc) must not fail the run: warn and fall back to the interpreter.
            let auto = matches!(aot_mode(), AotMode::Auto);
            if auto && aot_lib.is_some() && e.to_string().contains("AOT:") {
                eprintln!(
                    "warning: AOT image {} failed to load ({}); falling back to the interpreter",
                    aot_lib.as_deref().unwrap_or(""),
                    e
                );
                let mut o2 = opts.clone();
                o2.aot = None;
                aot_lib = None;
                Runtime::new(&app.manifest, &app.wasm, o2).map_err(|e| e.to_string())?
            } else {
                return Err(e.to_string());
            }
        }
    };
    let gfx_renderer: Option<Rc<RefCell<Renderer>>> = gfx_size.map(|(w, h)| {
        let r = Rc::new(RefCell::new(Renderer::new(w, h)));
        rt.attach_gfx(Box::new(HeadlessGfx {
            renderer: r.clone(),
        }));
        r
    });
    let allocs0 = allocs();
    let mut printed_logs = 0usize;
    let mut memory_peak_pages = rt.inst.memory_pages();
    // Steady-state window: after 3 warm-up steps, count allocations that happen
    // while steps run (shows the hot path does not allocate per step).
    let mut steady_base: Option<(u64, u64)> = None;

    macro_rules! flush_logs {
        () => {
            if print_logs {
                while printed_logs < rt.host.logs.len() {
                    let (lvl, msg) = rt.host.logs.get(printed_logs);
                    println!("[log:{}] {}", lvl, msg);
                    printed_logs += 1;
                }
            }
        };
    }

    macro_rules! pump_once {
        () => {{
            let o: PumpOutcome = rt.pump();
            let p = rt.inst.memory_pages();
            if p > memory_peak_pages {
                memory_peak_pages = p;
            }
            if steady_base.is_none() && rt.steps >= 3 {
                steady_base = Some((allocs(), rt.steps));
            }
            flush_logs!();
            o
        }};
    }

    rt.boot();
    let _ = pump_once!();

    for cmd in &cmds {
        if rt.is_done() {
            break;
        }
        match cmd {
            Cmd::Arg(_) => continue,
            Cmd::Bytes(bytes) => {
                if app.manifest.personality == Personality::Posix {
                    rt.feed_stdin(bytes);
                } else {
                    rt.push_text(&String::from_utf8_lossy(bytes));
                }
            }
            Cmd::Key(name) => {
                if app.manifest.personality == Personality::Posix {
                    if let Some(b) = key_to_bytes(name) {
                        rt.feed_stdin(&b);
                    } else {
                        rt.feed_stdin(name.as_bytes());
                    }
                } else {
                    let code = key_to_code(name).unwrap_or('?' as u32);
                    rt.push_key(code, 0);
                }
            }
            Cmd::Tick(ms) => rt.advance_tick(*ms),
            Cmd::Eof => rt.stdin_eof(),
            Cmd::Pressure(l) => rt.push_budget_pressure(*l),
            Cmd::Lifecycle(e) => rt.push_lifecycle(*e),
            Cmd::Pointer { event, buttons, x, y, dx, dy } => {
                rt.push_pointer(*event, *buttons, *x, *y, *dx, *dy)
            }
        }
        let _ = pump_once!();
    }
    // final drain
    for _ in 0..8 {
        if rt.is_done() {
            break;
        }
        let before = rt.steps;
        let _ = pump_once!();
        if rt.steps == before {
            break;
        }
    }

    let allocs_used = allocs().saturating_sub(allocs0);
    let (steady_allocs, steady_steps) = match steady_base {
        Some((a0, s0)) if rt.steps > s0 => (allocs().saturating_sub(a0), rt.steps - s0),
        _ => (0, 0),
    };
    let wall = t_wall.elapsed().as_nanos();
    let waiting_stdin = rt.waiting_for_stdin();
    let stdout = std::mem::take(&mut rt.host.stdout);
    let stderr = std::mem::take(&mut rt.host.stderr);
    let mut scr = Screen::new(tty_cols, tty_rows);
    scr.feed(&stdout);
    let mut out = RunOut {
        exit: rt.exit_code,
        fault: rt.fault.clone(),
        trace: std::mem::take(&mut rt.host.trace),
        logs: std::mem::take(&mut rt.host.logs),
        stdout,
        stderr,
        steps: rt.steps,
        step_times_ns: std::mem::take(&mut rt.step_times_ns),
        effects: rt.host.effects_count,
        allocs: allocs_used,
        steady_allocs,
        steady_steps,
        memory_peak_pages,
        waiting_stdin,
        screen: String::new(),
        total_wall_ns: wall,
        gfx_enabled: gfx_renderer.is_some(),
        frames_presented: gfx_renderer
            .as_ref()
            .map(|r| r.borrow().frames_presented())
            .unwrap_or(0),
        presented: gfx_renderer
            .as_ref()
            .and_then(|r| r.borrow().last_presented().cloned()),
        engine: if aot_lib.is_some() {
            "native"
        } else {
            "interp"
        },
        aot_lib,
    };
    out.screen = scr.snapshot();
    Ok(out)
}

fn print_out_json(o: &RunOut) {
    let esc = |s: &str| -> String {
        let mut r = String::new();
        for ch in s.chars() {
            match ch {
                '"' => r.push_str("\\\""),
                '\\' => r.push_str("\\\\"),
                '\n' => r.push_str("\\n"),
                '\r' => r.push_str("\\r"),
                '\t' => r.push_str("\\t"),
                c if (c as u32) < 0x20 => r.push_str(&format!("\\u{:04x}", c as u32)),
                c => r.push(c),
            }
        }
        r
    };
    let logs: Vec<String> = o
        .logs
        .iter()
        .map(|(l, m)| format!("{{\"level\":{},\"msg\":\"{}\"}}", l, esc(m)))
        .collect();
    println!(
        "{{\"exit\":{},\"fault\":{},\"steps\":{},\"effects\":{},\"logs\":[{}],\"stdout_bytes\":{},\"stderr_bytes\":{},\"trace_digest\":\"{}\",\"screen\":\"{}\",\"waiting_stdin\":{},\"gfx\":{},\"frames_presented\":{},\"engine\":\"{}\",\"aot_lib\":{}}}",
        o.exit.map(|c| c.to_string()).unwrap_or_else(|| "null".into()),
        o.fault.as_ref().map(|f| format!("\"{}\"", esc(f))).unwrap_or_else(|| "null".into()),
        o.steps,
        o.effects,
        logs.join(","),
        o.stdout.len(),
        o.stderr.len(),
        stepcore_abi::hex64(o.trace.effects_digest()),
        esc(&o.screen),
        o.waiting_stdin,
        o.gfx_enabled,
        o.frames_presented,
        o.engine,
        o.aot_lib
            .as_ref()
            .map(|p| format!("\"{}\"", esc(p)))
            .unwrap_or_else(|| "null".into())
    );
}

// ---- percentiles / budget ---------------------------------------------------

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn rss_kb() -> u64 {
    if let Ok(s) = fs::read_to_string("/proc/self/status") {
        for line in s.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(num) = rest.split_whitespace().next() {
                    return num.parse().unwrap_or(0);
                }
            }
        }
    }
    0
}

fn cmd_budget(args: &[String]) -> i32 {
    let mut app_path: Option<String> = None;
    let mut script_file: Option<String> = None;
    let mut sandbox: Option<String> = None;
    let mut runs: usize = 1;
    let mut json = false;
    let mut extra_args: Vec<String> = Vec::new();
    let mut gfx_size: Option<(u32, u32)> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--script" => {
                i += 1;
                script_file = args.get(i).cloned();
            }
            "--sandbox" => {
                i += 1;
                sandbox = args.get(i).cloned();
            }
            "--runs" => {
                i += 1;
                runs = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
            }
            "--arg" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    extra_args.push(v.clone());
                }
            }
            "--json" => json = true,
            "--no-aot" => set_aot_mode(AotMode::Off),
            "--aot" => {
                i += 1;
                match args.get(i) {
                    Some(v) => set_aot_mode(AotMode::Explicit(v.clone())),
                    None => {
                        eprintln!("--aot needs a FILE");
                        return 2;
                    }
                }
            }
            "--gfx" => gfx_size = Some((640, 480)),
            "--gfx-size" => {
                i += 1;
                match args.get(i).map(|s| parse_gfx_size(s)) {
                    Some(Ok(sz)) => gfx_size = Some(sz),
                    Some(Err(e)) => {
                        eprintln!("error: {}", e);
                        return 2;
                    }
                    None => {
                        eprintln!("--gfx-size needs WxH");
                        return 2;
                    }
                }
            }
            s if s.starts_with("--") => {
                eprintln!("unknown flag {}", s);
                return 2;
            }
            s => app_path = Some(s.to_string()),
        }
        i += 1;
    }
    let app_path = match app_path {
        Some(p) => p,
        None => {
            eprintln!(
                "usage: stepcore budget <app> --script FILE [--sandbox DIR] [--runs N] [--json] [--gfx [--gfx-size WxH]] [--aot LIB | --no-aot]"
            );
            return 2;
        }
    };
    let app = match load_app(&app_path) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {}", e);
            return 2;
        }
    };
    let script = match &script_file {
        Some(f) => match fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error reading script {}: {}", f, e);
                return 2;
            }
        },
        None => String::new(),
    };
    let tmp_root = std::env::temp_dir().join(format!("stepcore-budget-{}", std::process::id()));
    let sandbox = sandbox
        .map(PathBuf::from)
        .unwrap_or_else(|| tmp_root.join("sandbox"));

    let mut step_times: Vec<u64> = Vec::new();
    let mut steps = 0u64;
    let mut effects = 0u64;
    let mut total_allocs = 0u64;
    let mut total_steady_allocs = 0u64;
    let mut total_steady_steps = 0u64;
    let mut wall_ns = 0u128;
    let mut mem_peak = 0u32;
    let mut exit = None;
    let mut fault: Option<String> = None;
    let mut engine = "interp";
    let mut aot_lib: Option<String> = None;
    for r in 0..runs {
        let run_sandbox = if runs > 1 {
            tmp_root.join(format!("sandbox-{}", r))
        } else {
            sandbox.clone()
        };
        match run_script(
            &app,
            &script,
            &run_sandbox,
            HostConfig::default(),
            None,
            &extra_args,
            false,
            gfx_size,
        ) {
            Ok(o) => {
                step_times.extend(o.step_times_ns.iter().copied());
                steps += o.steps;
                effects += o.effects;
                total_allocs += o.allocs;
                total_steady_allocs += o.steady_allocs;
                total_steady_steps += o.steady_steps;
                wall_ns += o.total_wall_ns;
                mem_peak = mem_peak.max(o.memory_peak_pages);
                exit = o.exit;
                fault = o.fault;
                engine = o.engine;
                aot_lib = o.aot_lib.clone();
            }
            Err(e) => {
                eprintln!("error: {}", e);
                return 2;
            }
        }
    }
    step_times.sort_unstable();
    let p50 = percentile(&step_times, 0.50) as f64 / 1000.0;
    let p99 = percentile(&step_times, 0.99) as f64 / 1000.0;
    let max_t = step_times.last().copied().unwrap_or(0) as f64 / 1000.0;
    let mean = if step_times.is_empty() {
        0.0
    } else {
        step_times.iter().sum::<u64>() as f64 / step_times.len() as f64 / 1000.0
    };
    let allocs_per_step = if steps > 0 {
        total_allocs as f64 / steps as f64
    } else {
        0.0
    };
    let steady_per_step = if total_steady_steps > 0 {
        total_steady_allocs as f64 / total_steady_steps as f64
    } else {
        0.0
    };
    let rss = rss_kb();
    let module_size = app.wasm.len();
    if json {
        println!(
            "{{\"app\":\"{}\",\"runs\":{},\"module_bytes\":{},\"steps\":{},\"effects\":{},\"step_us\":{{\"mean\":{:.3},\"p50\":{:.3},\"p99\":{:.3},\"max\":{:.3}}},\"host_allocs\":{},\"host_allocs_per_step\":{:.3},\"host_allocs_steady\":{},\"host_allocs_steady_steps\":{},\"host_allocs_steady_per_step\":{:.3},\"guest_mem_peak_pages\":{},\"guest_mem_peak_bytes\":{},\"rss_kb\":{},\"wall_ms\":{:.2},\"exit\":{},\"fault\":{},\"engine\":\"{}\",\"aot_lib\":{}}}",
            app.manifest.name,
            runs,
            module_size,
            steps,
            effects,
            mean,
            p50,
            p99,
            max_t,
            total_allocs,
            allocs_per_step,
            total_steady_allocs,
            total_steady_steps,
            steady_per_step,
            mem_peak,
            mem_peak as u64 * 65536,
            rss,
            wall_ns as f64 / 1e6,
            exit.map(|c| c.to_string()).unwrap_or_else(|| "null".into()),
            fault.as_ref().map(|f| format!("\"{}\"", f.replace('"', "\\\""))).unwrap_or_else(|| "null".into()),
            engine,
            aot_lib
                .as_ref()
                .map(|p| format!("\"{}\"", p.replace('"', "\\\"")))
                .unwrap_or_else(|| "null".into()),
        );
    } else {
        println!("budget report for {}", app.manifest.name);
        println!(
            "  engine               {}",
            match &aot_lib {
                Some(p) => format!("native ({})", p),
                None => "interp".to_string(),
            }
        );
        println!("  module size          {} bytes", module_size);
        println!("  steps                {}", steps);
        println!("  effects              {}", effects);
        println!("  step time mean       {:.3} us", mean);
        println!("  step time p50        {:.3} us", p50);
        println!("  step time p99        {:.3} us", p99);
        println!("  step time max        {:.3} us", max_t);
        println!(
            "  host allocs          {} total, {:.3} per step",
            total_allocs, allocs_per_step
        );
        println!(
            "  host allocs steady   {} over {} steps after 3-step warm-up, {:.3} per step",
            total_steady_allocs, total_steady_steps, steady_per_step
        );
        println!(
            "  guest memory peak    {} pages ({} bytes)",
            mem_peak,
            mem_peak as u64 * 65536
        );
        println!("  host RSS             {} kB", rss);
        println!(
            "  wall time            {:.2} ms ({} run(s))",
            wall_ns as f64 / 1e6,
            runs
        );
        println!(
            "  exit                 {}",
            exit.map(|c| c.to_string()).unwrap_or_else(|| "idle".into())
        );
        if let Some(f) = &fault {
            println!("  fault                {}", f);
        }
    }
    if fault.is_some() {
        1
    } else {
        0
    }
}

// ---- replay -----------------------------------------------------------------

fn cmd_replay(args: &[String]) -> i32 {
    let mut app_path: Option<String> = None;
    let mut trace_file: Option<String> = None;
    let mut sandbox: Option<String> = None;
    let mut json = false;
    let mut extra_args: Vec<String> = Vec::new();
    let mut shot: Option<String> = None;
    let mut gfx_size_s = String::from("640x480");
    let mut gfx = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--gfx" => gfx = true,
            "--gfx-size" => {
                i += 1;
                match args.get(i) {
                    Some(v) => gfx_size_s = v.clone(),
                    None => {
                        eprintln!("--gfx-size needs WxH");
                        return 2;
                    }
                }
                gfx = true;
            }
            "--shot" => {
                i += 1;
                match args.get(i) {
                    Some(v) => shot = Some(v.clone()),
                    None => {
                        eprintln!("--shot needs a FILE");
                        return 2;
                    }
                }
                gfx = true;
            }
            "--trace" => {
                i += 1;
                trace_file = args.get(i).cloned();
            }
            "--sandbox" => {
                i += 1;
                sandbox = args.get(i).cloned();
            }
            "--arg" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    extra_args.push(v.clone());
                }
            }
            "--json" => json = true,
            "--no-aot" => set_aot_mode(AotMode::Off),
            "--aot" => {
                i += 1;
                match args.get(i) {
                    Some(v) => set_aot_mode(AotMode::Explicit(v.clone())),
                    None => {
                        eprintln!("--aot needs a FILE");
                        return 2;
                    }
                }
            }
            s if s.starts_with("--") => {
                eprintln!("unknown flag {}", s);
                return 2;
            }
            s => app_path = Some(s.to_string()),
        }
        i += 1;
    }
    let (app_path, trace_file) = match (app_path, trace_file) {
        (Some(a), Some(t)) => (a, t),
        _ => {
            eprintln!("usage: stepcore replay <app> --trace FILE [--sandbox DIR] [--json] [--gfx [--gfx-size WxH] [--shot FILE.png]] [--aot LIB | --no-aot]");
            return 2;
        }
    };
    let app = match load_app(&app_path) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {}", e);
            return 2;
        }
    };
    let bytes = match fs::read(&trace_file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error reading trace {}: {}", trace_file, e);
            return 2;
        }
    };
    let trace = match TraceLog::decode(&bytes) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("trace decode error: {}", e);
            return 2;
        }
    };
    let sandbox = sandbox
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("stepcore-replay-sandbox"));
    let mut opts = RuntimeOpts::new(sandbox);
    opts.args = extra_args;
    let aot_lib = resolve_aot_for(&app);
    opts.aot = aot_lib.clone();
    let (gfx_sink, gfx_renderer): (Option<Box<dyn GfxSink>>, Option<Rc<RefCell<Renderer>>>) = if gfx
    {
        match parse_gfx_size(&gfx_size_s) {
            Ok((w, h)) => {
                let r = Rc::new(RefCell::new(Renderer::new(w, h)));
                (
                    Some(Box::new(HeadlessGfx {
                        renderer: r.clone(),
                    }) as Box<dyn GfxSink>),
                    Some(r),
                )
            }
            Err(e) => {
                eprintln!("error: {}", e);
                return 2;
            }
        }
    } else {
        (None, None)
    };
    match Runtime::replay_with_gfx(&app.manifest, &app.wasm, &trace, opts, gfx_sink) {
        Ok(r) => {
            if let Some(sf) = &shot {
                match gfx_renderer
                    .as_ref()
                    .and_then(|r| r.borrow().last_presented().cloned())
                {
                    Some(fb) => {
                        if let Err(e) = write_png(sf, &fb) {
                            eprintln!("error: {}", e);
                            return 2;
                        }
                    }
                    None => {
                        eprintln!("error: --shot requested but replay presented no frame");
                        return 2;
                    }
                }
            }
            print_replay_report(
                &app.manifest.name,
                &r,
                json,
                if aot_lib.is_some() {
                    "native"
                } else {
                    "interp"
                },
                aot_lib.as_deref(),
            );
            if r.matched {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("replay error: {}", e);
            2
        }
    }
}

fn print_replay_report(
    name: &str,
    r: &ReplayReport,
    json: bool,
    engine: &str,
    aot_lib: Option<&str>,
) {
    if json {
        println!(
            "{{\"app\":\"{}\",\"matched\":{},\"inputs_consumed\":{},\"inputs_total\":{},\"effects_generated\":{},\"effects_recorded\":{},\"generated_digest\":\"{}\",\"recorded_digest\":\"{}\",\"first_mismatch\":{},\"engine\":\"{}\",\"aot_lib\":{}}}",
            name,
            r.matched,
            r.inputs_consumed,
            r.inputs_total,
            r.effects_generated,
            r.effects_recorded,
            stepcore_abi::hex64(r.generated_digest),
            stepcore_abi::hex64(r.recorded_digest),
            r.first_mismatch
                .as_ref()
                .map(|m| format!("\"{}\"", m.replace('"', "\\\"")))
                .unwrap_or_else(|| "null".into()),
            engine,
            aot_lib
                .map(|p| format!("\"{}\"", p.replace('"', "\\\"")))
                .unwrap_or_else(|| "null".into())
        );
    } else {
        println!(
            "replay {}: {} (inputs {}/{}, effects {}/{})",
            name,
            if r.matched { "MATCH" } else { "MISMATCH" },
            r.inputs_consumed,
            r.inputs_total,
            r.effects_generated,
            r.effects_recorded
        );
        println!(
            "  generated digest {} recorded digest {}",
            stepcore_abi::hex64(r.generated_digest),
            stepcore_abi::hex64(r.recorded_digest)
        );
        if let Some(m) = &r.first_mismatch {
            println!("  first mismatch: {}", m);
        }
        println!(
            "  engine {}",
            match aot_lib {
                Some(p) => format!("native ({})", p),
                None => "interp".to_string(),
            }
        );
    }
}

// ---- run --------------------------------------------------------------------

fn cmd_run(args: &[String]) -> i32 {
    let mut app_path: Option<String> = None;
    let mut script_file: Option<String> = None;
    let mut trace_file: Option<String> = None;
    let mut sandbox: Option<String> = None;
    let mut json = false;
    let mut raw = false;
    let mut no_auto_clock = false;
    let mut max_ops: Option<u64> = None;
    let mut extra_args: Vec<String> = Vec::new();
    let mut gfx = false;
    let mut gfx_size_s = String::from("640x480");
    let mut shot: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--script" => {
                i += 1;
                script_file = args.get(i).cloned();
            }
            "--trace" => {
                i += 1;
                trace_file = args.get(i).cloned();
            }
            "--sandbox" => {
                i += 1;
                sandbox = args.get(i).cloned();
            }
            "--arg" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    extra_args.push(v.clone());
                }
            }
            "--max-ops" => {
                i += 1;
                max_ops = args.get(i).and_then(|s| s.parse().ok());
            }
            "--json" => json = true,
            "--raw" => raw = true,
            "--gfx" => gfx = true,
            "--gfx-size" => {
                i += 1;
                match args.get(i) {
                    Some(v) => gfx_size_s = v.clone(),
                    None => {
                        eprintln!("--gfx-size needs WxH");
                        return 2;
                    }
                }
                gfx = true;
            }
            "--shot" => {
                i += 1;
                match args.get(i) {
                    Some(v) => shot = Some(v.clone()),
                    None => {
                        eprintln!("--shot needs a FILE");
                        return 2;
                    }
                }
                gfx = true;
            }
            "--shot-every" => {
                i += 1;
                match args.get(i) {
                    Some(v) => {
                        let dir = PathBuf::from(v);
                        if let Err(e) = fs::create_dir_all(&dir) {
                            eprintln!("--shot-every: cannot create {}: {}", dir.display(), e);
                            return 2;
                        }
                        let _ = SHOT_DIR.set(dir);
                    }
                    None => {
                        eprintln!("--shot-every needs a DIR");
                        return 2;
                    }
                }
                gfx = true;
            }
            "--aot" => {
                i += 1;
                match args.get(i) {
                    Some(v) => set_aot_mode(AotMode::Explicit(v.clone())),
                    None => {
                        eprintln!(
                            "--aot needs a FILE (an image from `stepcore aot --build/--cache`); use --no-aot to force the interpreter"
                        );
                        return 2;
                    }
                }
            }
            "--no-aot" => set_aot_mode(AotMode::Off),
            "--no-auto-clock" => no_auto_clock = true,
            s if s.starts_with("--") => {
                eprintln!("unknown flag {}", s);
                return 2;
            }
            s => app_path = Some(s.to_string()),
        }
        i += 1;
    }
    let app_path = match app_path {
        Some(p) => p,
        None => {
            eprintln!(
                "usage: stepcore run <app> [--script FILE] [--sandbox DIR] [--trace FILE] [--json] [--no-aot | --aot LIB]"
            );
            return 2;
        }
    };
    let app = match load_app(&app_path) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {}", e);
            return 2;
        }
    };
    let script = match &script_file {
        Some(f) => match fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error reading script {}: {}", f, e);
                return 2;
            }
        },
        None => String::new(),
    };
    let sandbox = sandbox
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let mut cfg = HostConfig::default();
    cfg.auto_clock = !no_auto_clock;
    let gfx_size = if gfx {
        match parse_gfx_size(&gfx_size_s) {
            Ok(sz) => Some(sz),
            Err(e) => {
                eprintln!("error: {}", e);
                return 2;
            }
        }
    } else {
        None
    };
    let out = match run_script(
        &app,
        &script,
        &sandbox,
        cfg,
        max_ops,
        &extra_args,
        !json && !raw,
        gfx_size,
    ) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {}", e);
            return 2;
        }
    };
    if raw {
        use std::io::Write;
        let _ = std::io::stdout().write_all(&out.stdout);
    } else if json {
        print_out_json(&out);
    } else {
        println!("--- {} console (80x24) ---", app.manifest.name);
        if !out.screen.is_empty() {
            println!("{}", out.screen);
        }
        if !out.stderr.is_empty() {
            println!("--- stderr ---");
            println!("{}", String::from_utf8_lossy(&out.stderr));
        }
        println!(
            "--- {} steps={} effects={} memory_peak={} pages frames={} exit={} ---",
            app.manifest.name,
            out.steps,
            out.effects,
            out.memory_peak_pages,
            out.frames_presented,
            out.exit
                .map(|c| c.to_string())
                .unwrap_or_else(|| "none".to_string())
        );
    }
    if let Some(tf) = &trace_file {
        let bytes = out.trace.encode();
        if let Err(e) = fs::write(tf, &bytes) {
            eprintln!("cannot write trace {}: {}", tf, e);
            return 2;
        }
    }
    if let Some(sf) = &shot {
        match &out.presented {
            Some(fb) => {
                if let Err(e) = write_png(sf, fb) {
                    eprintln!("error: {}", e);
                    return 2;
                }
            }
            None => {
                eprintln!("error: --shot requested but no frame was presented");
                return 2;
            }
        }
    }
    if let Some(f) = &out.fault {
        eprintln!("fault: {}", f);
        return 2;
    }
    if let Some(c) = out.exit {
        return c.rem_euclid(125);
    }
    0
}

// ---- demo --------------------------------------------------------------------

struct Checker {
    checks: Vec<(String, bool, String)>,
}

impl Checker {
    fn new() -> Checker {
        Checker { checks: Vec::new() }
    }
    fn add(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        let detail = detail.into();
        println!("{} {}", if ok { "PASS" } else { "FAIL" }, name);
        if !ok {
            println!("      {}", detail);
        }
        self.checks.push((name.to_string(), ok, detail));
    }
    fn summary(&self) -> i32 {
        let pass = self.checks.iter().filter(|c| c.1).count();
        println!("{}/{} checks passed", pass, self.checks.len());
        if pass == self.checks.len() {
            0
        } else {
            1
        }
    }
}

fn dist_dir() -> PathBuf {
    if let Ok(d) = std::env::var("STEPCORE_DIST") {
        return PathBuf::from(d);
    }
    for cand in ["dist", "../dist"] {
        let p = PathBuf::from(cand);
        if p.is_dir() {
            return p;
        }
    }
    PathBuf::from("dist")
}

fn demo_sandbox(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("stepcore-demo-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&p);
    let _ = fs::create_dir_all(&p);
    p
}

fn cmd_demo(_args: &[String]) -> i32 {
    set_aot_mode(AotMode::Off);
    let dist = dist_dir();
    let mut c = Checker::new();
    if !dist.is_dir() {
        eprintln!(
            "dist directory '{}' not found — run tools/build-apps.sh first",
            dist.display()
        );
        return 2;
    }
    let mut apps: std::collections::BTreeMap<String, App> = std::collections::BTreeMap::new();
    for name in [
        "hello-step",
        "kilo",
        "game2048",
        "breakout",
        "mandel",
        "spout",
    ] {
        let p = dist.join(format!("{}.wasm", name));
        match load_app(p.to_str().unwrap_or(name)) {
            Ok(a) => {
                apps.insert(name.to_string(), a);
            }
            Err(e) => {
                eprintln!("cannot load {}: {}", p.display(), e);
                return 2;
            }
        }
    }

    // ---- 1. hello-step: ABI step core, determinism, replay, file effects ----
    if let Some(app) = apps.get("hello-step") {
        let sb = demo_sandbox("hello");
        let script = "tick 16\ntick 16\nkey a\ntype hello\ntick 16\n";
        let r1 = run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            None,
        );
        let r2 = run_script(
            app,
            script,
            &demo_sandbox("hello2"),
            HostConfig::default(),
            None,
            &[],
            false,
            None,
        );
        match (&r1, &r2) {
            (Ok(a), Ok(b)) => {
                c.add(
                    "hello-step: no fault",
                    a.fault.is_none(),
                    format!("fault={:?}", a.fault),
                );
                c.add(
                    "hello-step: logs carry tick/key/text lines",
                    a.logs.iter().any(|(_, m)| m.contains("tick 3"))
                        && a.logs.iter().any(|(_, m)| m.contains("hello")),
                    format!("logs={:?}", a.logs),
                );
                let logf = sb.join("hello.log");
                let log_content = fs::read_to_string(&logf).unwrap_or_default();
                c.add(
                    "hello-step: FS_WRITE effects landed in sandbox hello.log",
                    log_content.contains("tick 1") && log_content.contains("tick 3"),
                    format!("hello.log={:?}", log_content),
                );
                let t1 = a.trace.encode();
                let t2 = b.trace.encode();
                c.add(
                    "hello-step: two runs produce byte-identical traces (determinism)",
                    t1 == t2 && !t1.is_empty(),
                    format!("len {} vs {}", t1.len(), t2.len()),
                );
                let mut opts = RuntimeOpts::new(sb.clone());
                opts.args = vec![app.manifest.name.clone()];
                match Runtime::replay(&app.manifest, &app.wasm, &a.trace, opts) {
                    Ok(rep) => c.add(
                        "hello-step: trace replay matches",
                        rep.matched,
                        format!("{:?}", rep.first_mismatch),
                    ),
                    Err(e) => c.add("hello-step: trace replay matches", false, e.to_string()),
                }
            }
            _ => c.add(
                "hello-step: runs",
                false,
                format!("{:?} / {:?}", r1.err(), r2.err()),
            ),
        }
    }

    // ---- 2. kilo: ported editor from source (POSIX personality) -------------
    if let Some(app) = apps.get("kilo") {
        let sb = demo_sandbox("kilo");
        fs::write(sb.join("doc.txt"), "hello\n").unwrap();
        // kilo: no modes — typing inserts at cursor; Ctrl-S save; Ctrl-Q quit.
        let script = "arg doc.txt\ntype \"line1\\rline2\\r\"\ntype \"\\x13\"\ntype \"\\x11\"\n";
        let mut opts = RuntimeOpts::new(sb.clone());
        opts.args = vec![app.manifest.name.clone(), "doc.txt".into()];
        match run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            None,
        ) {
            Ok(o) => {
                c.add(
                    "kilo: exits cleanly after Ctrl-S Ctrl-Q",
                    o.fault.is_none() && o.exit == Some(0),
                    format!("fault={:?} exit={:?}", o.fault, o.exit),
                );
                let content = fs::read_to_string(sb.join("doc.txt")).unwrap_or_default();
                c.add(
                    "kilo: edited file saved as expected",
                    content == "line1\nline2\nhello\n",
                    format!("doc.txt={:?}", content),
                );
                c.add(
                    "kilo: screen shows the edited text",
                    o.screen.contains("line1") && o.screen.contains("line2"),
                    format!("screen={:?}", o.screen),
                );
                c.add(
                    "kilo: console output non-empty",
                    !o.stdout.is_empty(),
                    format!("stdout {} bytes", o.stdout.len()),
                );
                match Runtime::replay(&app.manifest, &app.wasm, &o.trace, opts) {
                    Ok(rep) => c.add(
                        "kilo: trace replay matches (no sandbox needed)",
                        rep.matched,
                        format!("{:?}", rep.first_mismatch),
                    ),
                    Err(e) => c.add("kilo: trace replay matches", false, e.to_string()),
                }
            }
            Err(e) => c.add("kilo: runs", false, e),
        }
    }

    // ---- 3. game2048: ported game from source (POSIX personality) -----------
    if let Some(app) = apps.get("game2048") {
        let sb = demo_sandbox("2048");
        let script = "type \"a\"\ntype \"d\"\ntype \"s\"\ntype \"w\"\ntype \"q\"\ntype \"y\"\n";
        match run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            None,
        ) {
            Ok(o) => {
                c.add(
                    "2048: moves accepted, quits on q+y",
                    o.fault.is_none() && o.exit == Some(0),
                    format!("fault={:?} exit={:?}", o.fault, o.exit),
                );
                c.add(
                    "2048: screen renders the board",
                    o.screen.contains('2') || o.screen.contains('4'),
                    format!("screen={:?}", o.screen),
                );
                c.add(
                    "2048: printed the board (output non-empty)",
                    o.stdout.len() > 200,
                    format!("stdout {} bytes", o.stdout.len()),
                );
                let mut opts = RuntimeOpts::new(sb.clone());
                opts.args = vec![app.manifest.name.clone()];
                match Runtime::replay(&app.manifest, &app.wasm, &o.trace, opts) {
                    Ok(rep) => c.add(
                        "2048: trace replay matches",
                        rep.matched,
                        format!("{:?}", rep.first_mismatch),
                    ),
                    Err(e) => c.add("2048: trace replay matches", false, e.to_string()),
                }
            }
            Err(e) => c.add("2048: runs", false, e),
        }
    }

    // ---- 4. gfx2d: breakout game + mandelbrot utility -------------------------
    if let Some(app) = apps.get("breakout") {
        let sb = demo_sandbox("breakout");
        let script = "tick 16\ntick 16\nkey space\ntick 16\nkey right\ntick 16\nkey left\ntick 16\ntick 16\n";
        match run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            Some((640, 480)),
        ) {
            Ok(o) => {
                c.add(
                    "breakout: runs, no fault, frames presented",
                    o.fault.is_none() && o.frames_presented > 0,
                    format!("fault={:?} frames={}", o.fault, o.frames_presented),
                );
                let fb = o.presented.clone();
                c.add(
                    "breakout: 640x480 frame captured",
                    matches!(&fb, Some(f) if f.width == 640 && f.height == 480),
                    format!("presented={:?}", fb.as_ref().map(|f| (f.width, f.height))),
                );
                if let Some(f) = &fb {
                    let (mut bg, mut teal, mut orange) = (0u32, 0u32, 0u32);
                    for px in f.rgba.chunks_exact(4) {
                        let (r, g, b) = (px[0], px[1], px[2]);
                        if (r, g, b) == (10, 12, 22) {
                            bg += 1;
                        }
                        if r < 100 && g > 150 && b > 150 {
                            teal += 1;
                        }
                        if r > 200 && (80..=180).contains(&g) && b < 80 {
                            orange += 1;
                        }
                    }
                    c.add(
                        "breakout: background, brick and paddle pixels present",
                        bg > 1000 && orange > 1000 && teal > 50,
                        format!("bg={} orange={} teal={}", bg, orange, teal),
                    );
                    let png = stepcore_gfx::encode_png(f.width, f.height, &f.rgba);
                    let rt_ok = stepcore_gfx::decode_png(&png)
                        .map(|(w, h, rgba)| w == f.width && h == f.height && rgba == f.rgba)
                        .unwrap_or(false);
                    c.add(
                        "breakout: PNG snapshot roundtrips (encode -> decode -> same pixels)",
                        rt_ok,
                        format!("png {} bytes", png.len()),
                    );
                    // replay determinism: the replayed frame encodes to the same PNG bytes
                    let live_png = png;
                    let r_rep = Rc::new(RefCell::new(Renderer::new(640, 480)));
                    let mut opts = RuntimeOpts::new(sb.clone());
                    opts.args = vec![app.manifest.name.clone()];
                    let rep = Runtime::replay_with_gfx(
                        &app.manifest,
                        &app.wasm,
                        &o.trace,
                        opts,
                        Some(Box::new(HeadlessGfx {
                            renderer: r_rep.clone(),
                        })),
                    );
                    let replay_png = r_rep
                        .borrow()
                        .last_presented()
                        .map(|f| stepcore_gfx::encode_png(f.width, f.height, &f.rgba));
                    let ok = match &rep {
                        Ok(r) => r.matched && replay_png.as_deref() == Some(live_png.as_slice()),
                        Err(_) => false,
                    };
                    c.add(
                        "breakout: replay reproduces a byte-identical PNG snapshot",
                        ok,
                        format!(
                            "replay={:?}",
                            rep.as_ref().map(|r| (r.matched, r.first_mismatch.clone()))
                        ),
                    );
                }
            }
            Err(e) => c.add("breakout: runs", false, e),
        }
    }

    if let Some(app) = apps.get("mandel") {
        let sb = demo_sandbox("mandel");
        let script = "tick 16\nkey right\nkey +\nkey q\n";
        match run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            Some((640, 480)),
        ) {
            Ok(o) => {
                c.add(
                    "mandel: runs, quits on q with exit 0",
                    o.fault.is_none() && o.exit == Some(0) && o.frames_presented >= 2,
                    format!(
                        "fault={:?} exit={:?} frames={}",
                        o.fault, o.exit, o.frames_presented
                    ),
                );
                if let Some(f) = &o.presented {
                    let mut distinct = std::collections::BTreeSet::new();
                    let mut dark = 0u32;
                    for px in f.rgba.chunks_exact(4) {
                        distinct.insert((px[0] as u32) << 16 | (px[1] as u32) << 8 | px[2] as u32);
                        if px[0] < 12 && px[1] < 12 && px[2] < 26 {
                            dark += 1;
                        }
                    }
                    c.add(
                        "mandel: fractal frame has interior + many colors",
                        distinct.len() > 30 && dark > 500,
                        format!("distinct={} dark={}", distinct.len(), dark),
                    );
                } else {
                    c.add(
                        "mandel: fractal frame has interior + many colors",
                        false,
                        "no presented frame",
                    );
                }
                let r_rep = Rc::new(RefCell::new(Renderer::new(640, 480)));
                let mut opts = RuntimeOpts::new(sb.clone());
                opts.args = vec![app.manifest.name.clone()];
                let rep = Runtime::replay_with_gfx(
                    &app.manifest,
                    &app.wasm,
                    &o.trace,
                    opts,
                    Some(Box::new(HeadlessGfx {
                        renderer: r_rep.clone(),
                    })),
                );
                c.add(
                    "mandel: trace replay matches",
                    matches!(&rep, Ok(r) if r.matched),
                    format!(
                        "replay={:?}",
                        rep.as_ref().map(|r| (r.matched, r.first_mismatch.clone()))
                    ),
                );
            }
            Err(e) => c.add("mandel: runs", false, e),
        }
    }

    // ---- 4b. spout: real SDL 1.2 game rebuilt from source, POSIX + gfx2d shim ----
    if let Some(app) = apps.get("spout") {
        let sb = demo_sandbox("spout");
        let script = "key enter\nkey a\ntick 16\nkey right\ntick 16\nkey a\neof\n";
        match run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            Some((640, 480)),
        ) {
            Ok(o) => {
                c.add(
                    "spout: SDL 1.2 game runs under POSIX+gfx shim, clean exit",
                    o.fault.is_none() && o.exit == Some(0) && o.frames_presented > 0,
                    format!(
                        "fault={:?} exit={:?} frames={} effects={}",
                        o.fault, o.exit, o.frames_presented, o.effects
                    ),
                );
                if let Some(f) = &o.presented {
                    let mut white = 0u32;
                    let mut dark = 0u32;
                    let mut colored = 0u32;
                    for px in f.rgba.chunks_exact(4) {
                        let (r, g, b) = (px[0], px[1], px[2]);
                        if (r, g, b) == (255, 255, 255) {
                            white += 1;
                        } else if (r as u32) + (g as u32) + (b as u32) < 150 {
                            dark += 1;
                        } else if r != g || g != b {
                            colored += 1;
                        }
                    }
                    c.add(
                        "spout: 640x480 frame has white field, dark borders/ship, colored grains",
                        f.width == 640 && f.height == 480 && white > 100_000 && dark > 1_000,
                        format!("white={} dark={} colored={}", white, dark, colored),
                    );
                } else {
                    c.add(
                        "spout: 640x480 frame has white field, dark borders/ship, colored grains",
                        false,
                        "no presented frame",
                    );
                }
                let r_rep = Rc::new(RefCell::new(Renderer::new(640, 480)));
                let mut opts = RuntimeOpts::new(sb.clone());
                opts.args = vec![app.manifest.name.clone()];
                let rep = Runtime::replay_with_gfx(
                    &app.manifest,
                    &app.wasm,
                    &o.trace,
                    opts,
                    Some(Box::new(HeadlessGfx {
                        renderer: r_rep.clone(),
                    })),
                );
                c.add(
                    "spout: trace replay matches",
                    matches!(&rep, Ok(r) if r.matched),
                    format!(
                        "replay={:?}",
                        rep.as_ref().map(|r| (r.matched, r.first_mismatch.clone()))
                    ),
                );
            }
            Err(e) => c.add("spout: runs", false, e),
        }
    }

    // ---- 4. budget numbers ---------------------------------------------------
    if let Some(app) = apps.get("hello-step") {
        let sb = demo_sandbox("budget");
        let script = "tick 16\ntick 16\ntick 16\n";
        if let Ok(o) = run_script(
            app,
            script,
            &sb,
            HostConfig::default(),
            None,
            &[],
            false,
            None,
        ) {
            let mut times = o.step_times_ns.clone();
            times.sort_unstable();
            println!(
                "budget hello-step: steps={} effects={} step_p50={:.2}us step_p99={:.2}us host_allocs={} ({:.2}/step, steady {:.2}/step) mem_peak={} pages module={} bytes rss={} kB",
                o.steps,
                o.effects,
                percentile(&times, 0.5) as f64 / 1000.0,
                percentile(&times, 0.99) as f64 / 1000.0,
                o.allocs,
                if o.steps > 0 { o.allocs as f64 / o.steps as f64 } else { 0.0 },
                if o.steady_steps > 0 { o.steady_allocs as f64 / o.steady_steps as f64 } else { 0.0 },
                o.memory_peak_pages,
                app.wasm.len(),
                rss_kb()
            );
        }
    }

    c.summary()
}

// ---- main -------------------------------------------------------------------

/// `stepcore aot <module.wasm> -o out.c | --build out.(so|dll) | --cache DIR`
/// — wasm -> C native image (ADR 0004). `--build` transpiles and invokes the
/// system C compiler (`STEPCORE_CC` or gcc/cc/clang) to produce a shared
/// library the runtime can load with `--aot`. `--cache DIR` is the dist cache
/// mode: image `DIR/<stem>.<ext>` + metadata sidecar `<image>.aot` (wasm
/// FNV-1a 64 hash + length + transpiler version); an image that already
/// matches the wasm and the transpiler version is left untouched (skipped).
fn compile_shared_lib(c_path: &Path, lib_path: &Path) -> Result<String, String> {
    let cc_env = std::env::var("STEPCORE_CC").ok();
    let candidates: Vec<String> = match cc_env {
        Some(s) => vec![s],
        None => vec!["gcc".to_string(), "cc".to_string(), "clang".to_string()],
    };
    let mut last_err = String::new();
    for cc in candidates {
        let mut it = cc.split_whitespace();
        let prog = match it.next() {
            Some(p) => p,
            None => continue,
        };
        let mut cmd = std::process::Command::new(prog);
        for a in it {
            cmd.arg(a);
        }
        cmd.arg("-O2").arg("-shared");
        if !cfg!(windows) {
            cmd.arg("-fPIC");
        }
        cmd.arg("-o").arg(lib_path).arg(c_path).arg("-lm");
        match cmd.output() {
            Ok(o) if o.status.success() => return Ok(cc),
            Ok(o) => {
                let mut e = String::from_utf8_lossy(&o.stderr).to_string();
                if e.len() > 4000 {
                    e.truncate(4000);
                }
                last_err = e;
            }
            Err(e) => {
                last_err = format!("cannot run {}: {}", cc, e);
            }
        }
    }
    Err(format!("C compilation failed:\n{}", last_err))
}

/// Transpile `module` to C and compile it into `lib_path`; returns the compiler
/// used. The temporary C source is written next to the image and removed.
fn build_native_image(module: &stepcore_wasm::Module, lib_path: &Path) -> Result<String, String> {
    let c = stepcore_wasm::aot::transpile(module)?;
    let c_path = PathBuf::from(format!("{}.c", lib_path.display()));
    fs::write(&c_path, &c).map_err(|e| format!("write {}: {}", c_path.display(), e))?;
    let res = compile_shared_lib(&c_path, lib_path);
    let _ = fs::remove_file(&c_path);
    res
}

fn cmd_aot(args: &[String]) -> i32 {
    let mut wasm_path: Option<String> = None;
    let mut out_c: Option<String> = None;
    let mut out_lib: Option<String> = None;
    let mut cache_dir: Option<String> = None;
    let mut check_only = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                i += 1;
                out_c = args.get(i).cloned();
            }
            "--build" => {
                i += 1;
                out_lib = args.get(i).cloned();
            }
            "--cache" => {
                i += 1;
                cache_dir = args.get(i).cloned();
            }
            "--check" => check_only = true,
            s if !s.starts_with('-') && wasm_path.is_none() => wasm_path = Some(s.to_string()),
            s => {
                eprintln!("aot: unknown argument {}", s);
                return 2;
            }
        }
        i += 1;
    }
    let wasm_path = match wasm_path {
        Some(p) => p,
        None => {
            eprintln!(
                "usage: stepcore aot <module.wasm> -o out.c | --build out.(so|dll) | --cache DIR"
            );
            return 2;
        }
    };
    let wasm = match fs::read(&wasm_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("aot: {}: {}", wasm_path, e);
            return 2;
        }
    };
    let wasm_hex = stepcore_abi::hex64(stepcore_abi::digest64(&wasm));
    let stem = Path::new(&wasm_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("app")
        .to_string();

    // --cache DIR: the dist cache image (+ metadata sidecar), skipped if fresh.
    if let Some(dir) = &cache_dir {
        let dirp = PathBuf::from(dir);
        if let Err(e) = fs::create_dir_all(&dirp) {
            eprintln!("aot: cannot create {}: {}", dirp.display(), e);
            return 2;
        }
        let img = dirp.join(format!("{}{}", stem, aot_ext()));
        if check_only {
            // verify only: no build, no files touched (used by conformance/CI)
            if aot_meta_valid(&img, &wasm) {
                println!(
                    "aot: {}{}: up to date (wasm {}, transpiler {})",
                    stem,
                    aot_ext(),
                    wasm_hex,
                    stepcore_wasm::aot::AOT_VERSION
                );
                return 0;
            } else {
                eprintln!(
                    "aot: {}{}: stale or missing (expected wasm {}, transpiler {})",
                    stem,
                    aot_ext(),
                    wasm_hex,
                    stepcore_wasm::aot::AOT_VERSION
                );
                return 1;
            }
        } else if aot_meta_valid(&img, &wasm) {
            println!(
                "aot: {}{}: up to date (wasm {}, transpiler {}), skipped",
                stem,
                aot_ext(),
                wasm_hex,
                stepcore_wasm::aot::AOT_VERSION
            );
            return 0;
        }
        let module = match stepcore_wasm::Module::parse(&wasm) {
            Ok(m) => m,
            Err(t) => {
                eprintln!("aot: parse: {}", t);
                return 2;
            }
        };
        match build_native_image(&module, &img) {
            Ok(cc) => {
                if let Err(e) = write_aot_meta(&img, &wasm) {
                    eprintln!("aot: {}", e);
                    return 2;
                }
                println!(
                    "aot: {} -> {} ({} bytes) with {} (wasm {}, transpiler {})",
                    wasm_path,
                    img.display(),
                    fs::metadata(&img).map(|m| m.len()).unwrap_or(0),
                    cc,
                    wasm_hex,
                    stepcore_wasm::aot::AOT_VERSION
                );
                0
            }
            Err(e) => {
                eprintln!("aot: {}", e);
                3
            }
        }
    } else {
        let module = match stepcore_wasm::Module::parse(&wasm) {
            Ok(m) => m,
            Err(t) => {
                eprintln!("aot: parse: {}", t);
                return 2;
            }
        };
        let c = match stepcore_wasm::aot::transpile(&module) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("aot: {}", e);
                return 2;
            }
        };
        // `--build NAME` without an extension gets the platform extension.
        let out_lib = out_lib.map(|p| {
            let path = Path::new(&p);
            if path.extension().is_none() {
                format!("{}{}", p, aot_ext())
            } else {
                p
            }
        });
        let c_path: PathBuf = if let Some(p) = &out_c {
            PathBuf::from(p)
        } else if let Some(p) = &out_lib {
            PathBuf::from(format!("{}.c", p))
        } else {
            eprintln!("aot: need -o FILE (C source), --build FILE (shared library) or --cache DIR");
            return 2;
        };
        if let Err(e) = fs::write(&c_path, &c) {
            eprintln!("aot: write {}: {}", c_path.display(), e);
            return 2;
        }
        println!(
            "aot: {} -> {} ({} bytes of C)",
            wasm_path,
            c_path.display(),
            c.len()
        );
        let Some(libp) = out_lib else {
            return 0;
        };
        let lib_path = PathBuf::from(&libp);
        match compile_shared_lib(&c_path, &lib_path) {
            Ok(cc) => {
                if let Err(e) = write_aot_meta(&lib_path, &wasm) {
                    eprintln!("aot: {}", e);
                    return 2;
                }
                println!(
                    "aot: built {} ({} bytes) with {}",
                    libp,
                    fs::metadata(&lib_path).map(|m| m.len()).unwrap_or(0),
                    cc
                );
                0
            }
            Err(e) => {
                eprintln!("aot: {}", e);
                3
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(|s| s.as_str()) {
        Some("--version") | Some("-V") | Some("version") => {
            println!("stepcore {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("run") => cmd_run(&args[1..]),
        Some("replay") => cmd_replay(&args[1..]),
        Some("budget") => cmd_budget(&args[1..]),
        Some("demo") => cmd_demo(&args[1..]),
        Some("aot") => cmd_aot(&args[1..]),
        Some("help") | Some("--help") | Some("-h") | None => {
            println!(
                "stepcore {} — StepCore headless host",
                env!("CARGO_PKG_VERSION")
            );
            println!("usage:");
            println!("  stepcore run <app-dir|module.wasm> [--script FILE] [--sandbox DIR] [--trace FILE] [--json] [--raw]");
            println!(
                "               [--gfx [--gfx-size WxH] [--shot FILE.png]] [--aot LIB | --no-aot]"
            );
            println!("  stepcore replay <app> --trace FILE [--sandbox DIR] [--json] [--gfx [--gfx-size WxH] [--shot FILE.png]] [--aot LIB | --no-aot]");
            println!(
                "  stepcore budget <app> --script FILE [--sandbox DIR] [--runs N] [--gfx] [--json] [--aot LIB | --no-aot]"
            );
            println!("  stepcore demo");
            println!(
                "  stepcore aot <module.wasm> -o out.c | --build out[.so|.dll] | --cache DIR   (native AOT image)"
            );
            println!(
                "  auto AOT: <wasm dir>/aot/<app>.so|.dll is used when its .aot metadata matches the wasm hash; --no-aot or STEPCORE_AOT=0 disables"
            );
            println!("  stepcore version");
            println!("  (desktop window host: separate binary `stepcore-window <app> [--sandbox DIR] [--size WxH]`)");
            0
        }
        Some(other) => {
            eprintln!("unknown command '{}' (try: stepcore help)", other);
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    #[test]
    fn percentile_edges() {
        let v = [10u64, 20, 30, 40];
        assert_eq!(super::percentile(&v, 0.0), 10);
        assert_eq!(super::percentile(&v, 0.5), 30);
        assert_eq!(super::percentile(&v, 1.0), 40);
        assert_eq!(super::percentile(&[], 0.5), 0);
    }
}
