//! CLI-level tests for the AOT cache (issue #4): auto-pickup of
//! `<wasm dir>/aot/<app>.<ext>` verified by `<image>.aot` metadata, explicit
//! `--aot`, `--no-aot` / STEPCORE_AOT=0, fallback on a corrupt image, and the
//! `stepcore aot --cache DIR` skip-on-hash behaviour.
//!
//! These tests need no C compiler when `dist/aot` is present (it is committed).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_stepcore")
}

fn dist() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist")
}

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "stepcore-cli-aot-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn lib_ext() -> &'static str {
    if cfg!(target_os = "windows") {
        ".dll"
    } else if cfg!(target_os = "macos") {
        ".dylib"
    } else {
        ".so"
    }
}

/// Copy hello-step.wasm + manifest + the committed cache image into `dir`.
/// Returns None when the repo's dist/aot cache is missing (test skips).
fn setup_app(tag: &str) -> Option<PathBuf> {
    let d = dist();
    let img_name = format!("hello-step{}", lib_ext());
    let src_img = d.join("aot").join(&img_name);
    let src_meta = d.join("aot").join(format!("{}.aot", img_name));
    if !src_img.is_file() || !src_meta.is_file() {
        return None;
    }
    let dir = tmp(tag);
    fs::copy(d.join("hello-step.wasm"), dir.join("hello-step.wasm")).ok()?;
    fs::copy(
        d.join("hello-step.manifest.json"),
        dir.join("hello-step.manifest.json"),
    )
    .ok()?;
    fs::create_dir_all(dir.join("aot")).ok()?;
    fs::copy(&src_img, dir.join("aot").join(&img_name)).ok()?;
    fs::copy(&src_meta, dir.join("aot").join(format!("{}.aot", img_name))).ok()?;
    fs::write(dir.join("s.script"), "tick 10\ntick 10\ntick 10\ntick 10\n").ok()?;
    Some(dir)
}

fn digest_of(json: &str) -> String {
    let key = "\"trace_digest\":\"";
    let i = json.find(key).map(|i| i + key.len()).unwrap_or(0);
    json[i..].chars().take(16).collect()
}

fn run_cli(args: &[&str], env_off: bool) -> (bool, String, String) {
    let mut c = Command::new(bin());
    c.args(args);
    if env_off {
        c.env("STEPCORE_AOT", "0");
    } else {
        c.env_remove("STEPCORE_AOT");
    }
    let o = c.output().expect("spawn stepcore");
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
    )
}

#[test]
fn auto_pickup_uses_cached_image_and_flags_switch_engine() {
    let Some(dir) = setup_app("pickup") else {
        eprintln!("skip: dist/aot cache not built (run tools/build-aot.sh)");
        return;
    };
    let wasm = dir.join("hello-step.wasm");
    let script = dir.join("s.script");
    let sb = |tag: &str| dir.join(format!("sb-{}", tag));
    let w = wasm.to_str().unwrap();
    let sc = script.to_str().unwrap();

    // default: auto-pickup of <wasm dir>/aot/hello-step.<ext>
    let (ok, out, err) = run_cli(
        &[
            "run",
            w,
            "--script",
            sc,
            "--sandbox",
            sb("auto").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(ok, "run failed: out={} err={}", out, err);
    assert!(
        out.contains("\"engine\":\"native\""),
        "expected native: {}",
        out
    );
    assert!(out.contains("\"fault\":null"), "{}", out);
    let d_native = digest_of(&out);

    // --no-aot forces the interpreter
    let (ok, out, _) = run_cli(
        &[
            "run",
            w,
            "--no-aot",
            "--script",
            sc,
            "--sandbox",
            sb("noaot").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(ok, "{}", out);
    assert!(out.contains("\"engine\":\"interp\""), "{}", out);
    assert_eq!(
        digest_of(&out),
        d_native,
        "engine must not change the effects"
    );

    // STEPCORE_AOT=0 also disables auto-pickup
    let (ok, out, _) = run_cli(
        &[
            "run",
            w,
            "--script",
            sc,
            "--sandbox",
            sb("env").to_str().unwrap(),
            "--json",
        ],
        true,
    );
    assert!(ok, "{}", out);
    assert!(out.contains("\"engine\":\"interp\""), "{}", out);

    // explicit --aot FILE
    let img = dir.join("aot").join(format!("hello-step{}", lib_ext()));
    let (ok, out, _) = run_cli(
        &[
            "run",
            w,
            "--aot",
            img.to_str().unwrap(),
            "--script",
            sc,
            "--sandbox",
            sb("explicit").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(ok, "{}", out);
    assert!(out.contains("\"engine\":\"native\""), "{}", out);
    assert_eq!(digest_of(&out), d_native);

    // replay under the auto-picked image still matches
    let trace = dir.join("t.sctrace");
    let (ok, _, _) = run_cli(
        &[
            "run",
            w,
            "--script",
            sc,
            "--sandbox",
            sb("trace").to_str().unwrap(),
            "--trace",
            trace.to_str().unwrap(),
        ],
        false,
    );
    assert!(ok);
    let (ok, out, _) = run_cli(
        &[
            "replay",
            w,
            "--trace",
            trace.to_str().unwrap(),
            "--sandbox",
            sb("replay").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(ok, "{}", out);
    assert!(out.contains("\"matched\":true"), "{}", out);
    assert!(out.contains("\"engine\":\"native\""), "{}", out);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn auto_pickup_rejects_stale_metadata_and_falls_back_on_corrupt_image() {
    let Some(dir) = setup_app("stale") else {
        eprintln!("skip: dist/aot cache not built");
        return;
    };
    let wasm = dir.join("hello-step.wasm");
    let script = dir.join("s.script");
    let w = wasm.to_str().unwrap();
    let sc = script.to_str().unwrap();
    let (ok, out, _) = run_cli(
        &[
            "run",
            w,
            "--no-aot",
            "--script",
            sc,
            "--sandbox",
            dir.join("sb-i").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(ok);
    let d_interp = digest_of(&out);

    // stale metadata (hash of another wasm): image must NOT be picked up
    let img = dir.join("aot").join(format!("hello-step{}", lib_ext()));
    let meta = dir.join("aot").join(format!("hello-step{}.aot", lib_ext()));
    let good_meta = fs::read_to_string(&meta).unwrap();
    let bad_meta = good_meta
        .lines()
        .map(|l| {
            if l.starts_with("wasm_fnv1a64=") {
                "wasm_fnv1a64=0000000000000000"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&meta, bad_meta).unwrap();
    let (ok, out, err) = run_cli(
        &[
            "run",
            w,
            "--script",
            sc,
            "--sandbox",
            dir.join("sb-stale").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(ok, "out={} err={}", out, err);
    assert!(
        out.contains("\"engine\":\"interp\""),
        "stale image used: {}",
        out
    );
    assert_eq!(digest_of(&out), d_interp);

    // valid metadata + corrupt image: warning + fallback to interpreter
    fs::write(&meta, &good_meta).unwrap();
    fs::write(&img, b"not a shared library").unwrap();
    let (ok, out, err) = run_cli(
        &[
            "run",
            w,
            "--script",
            sc,
            "--sandbox",
            dir.join("sb-corrupt").to_str().unwrap(),
            "--json",
        ],
        false,
    );
    assert!(
        ok,
        "corrupt image must not fail the run: out={} err={}",
        out, err
    );
    assert!(out.contains("\"engine\":\"interp\""), "{}", out);
    assert!(
        err.contains("falling back to the interpreter"),
        "stderr: {}",
        err
    );
    assert_eq!(digest_of(&out), d_interp);
    let _ = fs::remove_dir_all(&dir);
}

fn compiler_available() -> bool {
    for c in ["gcc", "cc", "clang"] {
        if Command::new(c)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

#[test]
fn aot_cache_skips_fresh_image_and_rebuilds_on_hash_mismatch() {
    let Some(dir) = setup_app("cache") else {
        eprintln!("skip: dist/aot cache not built");
        return;
    };
    let wasm = dir.join("hello-step.wasm");
    let w = wasm.to_str().unwrap();

    // metadata valid -> aot --cache must skip the build (no compiler needed)
    let (ok, out, err) = run_cli(
        &["aot", w, "--cache", dir.join("aot").to_str().unwrap()],
        false,
    );
    assert!(ok, "out={} err={}", out, err);
    assert!(
        out.contains("up to date") && out.contains("skipped"),
        "{}",
        out
    );
    assert!(
        !out.contains("with gcc") && !out.contains("with cc"),
        "rebuilt: {}",
        out
    );

    // metadata hash mismatch -> rebuild (needs a C compiler; otherwise skip)
    if !compiler_available() {
        eprintln!("skip rebuild half: no C compiler");
        return;
    }
    let meta = dir.join("aot").join(format!("hello-step{}.aot", lib_ext()));
    let good_meta = fs::read_to_string(&meta).unwrap();
    let bad_meta = good_meta
        .lines()
        .map(|l| {
            if l.starts_with("wasm_fnv1a64=") {
                "wasm_fnv1a64=1111111111111111"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&meta, bad_meta).unwrap();
    let (ok, out, err) = run_cli(
        &["aot", w, "--cache", dir.join("aot").to_str().unwrap()],
        false,
    );
    assert!(ok, "out={} err={}", out, err);
    assert!(
        !out.contains("up to date"),
        "mismatch was not rebuilt: {}",
        out
    );
    let restored = fs::read_to_string(&meta).unwrap();
    let hex = stepcore_abi::hex64(stepcore_abi::digest64(&fs::read(&wasm).unwrap()));
    assert!(
        restored.contains(&format!("wasm_fnv1a64={}", hex)),
        "{}",
        restored
    );
    let _ = fs::remove_dir_all(&dir);
}
