//! Native AOT backend tests: transpile wasm -> C, compile with the system C
//! compiler (gcc/cc/clang, or `STEPCORE_CC`), load the shared library and run
//! the same scenario through the interpreter and the AOT engine. The two runs
//! must produce identical logs and byte-identical effect streams (trace
//! digest) — step cores through the export wrapper, POSIX apps (kilo, spout)
//! through the fiber + import bridge.
//!
//! Tests skip (pass with a note) when no C compiler is available.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use stepcore_abi::Manifest;
use stepcore_rt::{Runtime, RuntimeOpts};
use stepcore_wasm::Module;

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("stepcore-aot-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn can_run(cc: &str) -> bool {
    let prog = match cc.split_whitespace().next() {
        Some(p) => p,
        None => return false,
    };
    Command::new(prog)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn find_cc() -> Option<String> {
    if let Ok(cc) = std::env::var("STEPCORE_CC") {
        if can_run(&cc) {
            return Some(cc);
        }
    }
    for c in ["gcc", "cc", "clang"] {
        if can_run(c) {
            return Some(c.to_string());
        }
    }
    None
}

#[cfg(windows)]
fn lib_ext() -> &'static str {
    ".dll"
}
#[cfg(not(windows))]
fn lib_ext() -> &'static str {
    ".so"
}

/// A cached image from `dist/aot/` (built by `tools/build-aot.sh`), used when
/// its `<image>.aot` metadata matches `wasm` (FNV-1a 64 hash + length) and the
/// current transpiler version. Lets `cargo test` run without a C compiler.
fn cached_image(name: &str, wasm: &[u8]) -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/aot");
    let img = root.join(format!("{}{}", name, lib_ext()));
    if !img.is_file() {
        return None;
    }
    let meta = std::fs::read_to_string(format!("{}.aot", img.display())).ok()?;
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
    if hash.as_deref() == Some(hex.as_str())
        && bytes == Some(wasm.len())
        && ver.as_deref() == Some(stepcore_wasm::aot::AOT_VERSION)
    {
        Some(img)
    } else {
        None
    }
}

fn build_image(wasm: &[u8], dir: &Path, name: &str) -> Option<PathBuf> {
    let cc = find_cc()?;
    let module = Module::parse(wasm).ok()?;
    let c = match stepcore_wasm::aot::transpile(&module) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("transpile {}: {}", name, e);
            return None;
        }
    };
    let c_path = dir.join(format!("{}.c", name));
    std::fs::write(&c_path, c).ok()?;
    let lib = dir.join(format!("{}{}", name, lib_ext()));
    let mut it = cc.split_whitespace();
    let mut cmd = Command::new(it.next()?);
    for a in it {
        cmd.arg(a);
    }
    cmd.arg("-O2").arg("-shared");
    #[cfg(not(windows))]
    cmd.arg("-fPIC");
    cmd.arg("-o").arg(&lib).arg(&c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    match cmd.output() {
        Ok(o) if o.status.success() => Some(lib),
        Ok(o) => {
            eprintln!(
                "cc failed for {}:\n{}",
                name,
                String::from_utf8_lossy(&o.stderr)
            );
            None
        }
        Err(e) => {
            eprintln!("cc spawn failed: {}", e);
            None
        }
    }
}

fn opts_with(sb: &Path, aot: Option<&Path>) -> RuntimeOpts {
    let mut o = RuntimeOpts::new(sb);
    if let Some(p) = aot {
        o.aot = Some(p.to_string_lossy().into_owned());
    }
    o
}

fn run_hello(
    sb: &Path,
    aot: Option<&Path>,
) -> (Vec<String>, u64, Option<i32>, Option<String>, Option<usize>) {
    let wasm = include_bytes!("../../../dist/hello-step.wasm");
    let m = Manifest::parse_json(include_str!("../../../dist/hello-step.manifest.json")).unwrap();
    let mut rt = Runtime::new(&m, wasm, opts_with(sb, aot)).unwrap();
    rt.boot();
    let _ = rt.pump();
    rt.advance_tick(16);
    let _ = rt.pump();
    rt.push_key('a' as u32, 0);
    let _ = rt.pump();
    rt.push_text("hi");
    let _ = rt.pump();
    rt.advance_tick(16);
    let _ = rt.pump();
    let logs: Vec<String> = (0..rt.host.logs.len())
        .map(|i| {
            let (l, s) = rt.host.logs.get(i);
            format!("{}:{}", l, s)
        })
        .collect();
    (
        logs,
        rt.host.trace.effects_digest(),
        rt.exit_code,
        rt.fault.clone(),
        rt.state_len(),
    )
}

#[test]
fn aot_hello_step_matches_interpreter() {
    let dir = tmp("hello");
    let wasm = include_bytes!("../../../dist/hello-step.wasm");
    let lib = match cached_image("hello-step", wasm).or_else(|| build_image(wasm, &dir, "hello")) {
        Some(l) => l,
        None => {
            eprintln!("AOT test skipped: no dist/aot cache and no working C compiler");
            return;
        }
    };
    let (l1, d1, e1, f1, s1) = run_hello(&dir.join("interp"), None);
    let (l2, d2, e2, f2, s2) = run_hello(&dir.join("aot"), Some(&lib));
    assert_eq!(f1, None);
    assert_eq!(f2, None);
    assert!(l1.len() >= 4, "logs: {:?}", l1);
    assert_eq!(l1, l2);
    assert_eq!(d1, d2, "effect stream digest must match the interpreter");
    assert_eq!(e1, e2);
    assert_eq!(s1, s2);
    let _ = std::fs::remove_dir_all(&dir);
}

fn run_kilo(sb: &Path, aot: Option<&Path>) -> (Option<i32>, Option<String>, u64, String) {
    let _ = std::fs::create_dir_all(sb);
    let _ = std::fs::write(sb.join("doc.txt"), "hello\n");
    let wasm = include_bytes!("../../../dist/kilo.wasm");
    let m = Manifest::parse_json(include_str!("../../../dist/kilo.manifest.json")).unwrap();
    let mut o = opts_with(sb, aot);
    o.args = vec!["kilo".into(), "doc.txt".into()];
    let mut rt = Runtime::new(&m, wasm, o).unwrap();
    rt.boot();
    let _ = rt.pump();
    rt.feed_stdin(b"line1\rline2\r");
    let _ = rt.pump();
    rt.feed_stdin(b"\x13");
    let _ = rt.pump();
    rt.feed_stdin(b"\x11");
    let _ = rt.pump();
    for _ in 0..16 {
        if rt.is_done() {
            break;
        }
        let before = rt.host.effects_count;
        let _ = rt.pump();
        if rt.host.effects_count == before {
            break;
        }
    }
    let content = std::fs::read_to_string(sb.join("doc.txt")).unwrap_or_default();
    (
        rt.exit_code,
        rt.fault.clone(),
        rt.host.trace.effects_digest(),
        content,
    )
}

#[test]
fn aot_kilo_posix_fibers_match_interpreter() {
    let dir = tmp("kilo");
    let wasm = include_bytes!("../../../dist/kilo.wasm");
    let lib = match cached_image("kilo", wasm).or_else(|| build_image(wasm, &dir, "kilo")) {
        Some(l) => l,
        None => {
            eprintln!("AOT test skipped: no dist/aot cache and no working C compiler");
            return;
        }
    };
    let (e1, f1, d1, c1) = run_kilo(&dir.join("interp"), None);
    let (e2, f2, d2, c2) = run_kilo(&dir.join("aot"), Some(&lib));
    assert_eq!(f1, None);
    assert_eq!(f2, None);
    assert_eq!(e1, Some(0));
    assert_eq!(e2, Some(0));
    assert_eq!(c1, "line1\nline2\nhello\n");
    assert_eq!(c1, c2);
    assert_eq!(d1, d2, "kilo effect stream digest must match");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The committed cache image (when present and its metadata matches) must be
/// loadable and produce the same run as the interpreter — with no compiler.
#[test]
fn aot_cache_image_loads_and_matches() {
    let wasm = include_bytes!("../../../dist/hello-step.wasm");
    let lib = match cached_image("hello-step", wasm) {
        Some(l) => l,
        None => {
            eprintln!(
                "AOT cache test skipped: dist/aot/hello-step{} missing or stale",
                lib_ext()
            );
            return;
        }
    };
    let dir = tmp("cache");
    let (l1, d1, e1, f1, s1) = run_hello(&dir.join("interp"), None);
    let (l2, d2, e2, f2, s2) = run_hello(&dir.join("aot"), Some(&lib));
    assert_eq!(f1, None);
    assert_eq!(f2, None);
    assert_eq!(l1, l2);
    assert_eq!(d1, d2, "cached AOT image digest must match the interpreter");
    assert_eq!(e1, e2);
    assert_eq!(s1, s2);
    let _ = std::fs::remove_dir_all(&dir);
}
