//! Cheap fork: shared immutable state head + copy-on-write draft, commit/abort.
//!
//! A fork of a step-core process must not copy the state bytes (the child
//! references the parent's head and materializes its own buffer lazily on the
//! first step), the child must be isolated from the parent, and `commit_from`
//! must adopt the child's state in O(1) while dropping the child is an abort.

use std::sync::Arc;

use stepcore_abi::Manifest;
use stepcore_rt::{Runtime, RuntimeOpts};

fn tmp_sandbox(tag: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("stepcore-fork-{}-{}", tag, std::process::id()));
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

/// Tick the process once (hello-step keeps `ticks` and `keys` counters in its
/// 8-byte state and logs every input).
fn tick(rt: &mut Runtime) {
    rt.advance_tick(16);
    rt.pump();
}

fn state_u32(rt: &Runtime, off: usize) -> u32 {
    let st = &rt.step.as_ref().unwrap().state;
    u32::from_le_bytes([st[off], st[off + 1], st[off + 2], st[off + 3]])
}

#[test]
fn fork_shares_head_and_copies_no_state_bytes() {
    let sb = tmp_sandbox("share");
    let mut rt = hello_runtime(&sb);
    rt.boot();
    rt.pump();
    tick(&mut rt);
    tick(&mut rt);

    // A big live state: the fork must not copy it.
    let big = 60 * 1024; // within STEP_STATE_CAP (64 KiB)
    {
        let s = rt.step.as_mut().unwrap();
        s.state = vec![0xABu8; big];
        s.dirty = true;
        s.head = None;
    }
    let parent_head_before = rt.step.as_ref().unwrap().head.clone();
    assert!(parent_head_before.is_none());

    let child = rt.fork().unwrap();
    let p_head = rt.step.as_ref().unwrap().head.clone().unwrap();
    let c_head = child.step.as_ref().unwrap().head.clone().unwrap();
    assert!(
        Arc::ptr_eq(&p_head, &c_head),
        "fork must share the head Arc"
    );
    assert_eq!(p_head.len(), big);
    assert_eq!(rt.state_len(), Some(big));
    assert_eq!(child.state_len(), Some(big));
    assert!(
        child.step.as_ref().unwrap().deferred,
        "child starts as a lazy view"
    );
    assert_eq!(
        child.step.as_ref().unwrap().state.capacity(),
        0,
        "child must not allocate a state buffer at fork time"
    );
    assert!(
        !rt.step.as_ref().unwrap().dirty,
        "fork leaves a fresh snapshot"
    );

    // A second fork of the same (unchanged) state reuses the very same head.
    let child2 = rt.fork().unwrap();
    let c2_head = child2.step.as_ref().unwrap().head.clone().unwrap();
    assert!(Arc::ptr_eq(&p_head, &c2_head));
    assert!(Arc::strong_count(&p_head) >= 3);

    // The child materializes its own copy only when it steps.
    let mut child = child;
    child.push_key('a' as u32, 0);
    child.pump();
    assert!(!child.step.as_ref().unwrap().deferred);
    assert_eq!(child.step.as_ref().unwrap().state.len(), 8);
    // The head snapshot the child was forked from is unchanged (still 60 KiB).
    assert_eq!(
        child.step.as_ref().unwrap().head.as_ref().unwrap().len(),
        big
    );
    drop(child2);
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn fork_child_is_isolated_and_drop_is_abort() {
    let sb = tmp_sandbox("isolated");
    let mut rt = hello_runtime(&sb);
    rt.boot();
    rt.pump();
    tick(&mut rt);
    tick(&mut rt);
    let parent_state = rt.step.as_ref().unwrap().state.clone();
    assert_eq!(state_u32(&rt, 0), 2, "two ticks counted");
    assert_eq!(state_u32(&rt, 4), 0);

    // Child runs three ticks and a key press ahead of the parent.
    let mut child = rt.fork().unwrap();
    tick(&mut child);
    tick(&mut child);
    tick(&mut child);
    child.push_key('x' as u32, 0);
    child.pump();
    assert_eq!(state_u32(&child, 0), 5);
    assert_eq!(state_u32(&child, 4), 1);

    // Parent is untouched by everything the child did.
    assert_eq!(rt.step.as_ref().unwrap().state, parent_state);
    assert_eq!(state_u32(&rt, 0), 2);
    assert_eq!(state_u32(&rt, 4), 0);

    // Abort = drop the child; the parent keeps its own timeline.
    drop(child);
    tick(&mut rt);
    assert_eq!(state_u32(&rt, 0), 3);
    assert_eq!(state_u32(&rt, 4), 0);
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn fork_commit_adopts_child_state_o1_and_keeps_going() {
    let sb = tmp_sandbox("commit");
    let mut rt = hello_runtime(&sb);
    rt.boot();
    rt.pump();
    tick(&mut rt);
    assert_eq!(state_u32(&rt, 0), 1);

    let mut child = rt.fork().unwrap();
    tick(&mut child);
    tick(&mut child);
    child.push_key('a' as u32, 0);
    child.pump();
    let child_state = child.step.as_ref().unwrap().state.clone();
    assert_eq!(state_u32(&child, 0), 3);
    assert_eq!(state_u32(&child, 4), 1);

    // Commit: parent adopts the child's buffer; the next tick continues from 3.
    rt.commit_from(child).unwrap();
    assert_eq!(rt.step.as_ref().unwrap().state, child_state);
    assert_eq!(state_u32(&rt, 0), 3);
    assert_eq!(state_u32(&rt, 4), 1);
    tick(&mut rt);
    assert_eq!(state_u32(&rt, 0), 4);
    assert_eq!(state_u32(&rt, 4), 1);

    // A child that never stepped commits as a shared head (still O(1)).
    let c2 = rt.fork().unwrap();
    rt.commit_from(c2).unwrap();
    assert!(rt.step.as_ref().unwrap().deferred);
    assert_eq!(rt.state_len(), Some(8));
    tick(&mut rt);
    assert_eq!(
        state_u32(&rt, 0),
        5,
        "materialized head continues the timeline"
    );
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn fork_rejects_posix_and_foreign_children() {
    let sb = tmp_sandbox("reject");
    // POSIX processes have no state blob: fork refuses with a readable error.
    let wasm = include_bytes!("../../../dist/kilo.wasm");
    let manifest_text = include_str!("../../../dist/kilo.manifest.json");
    let m = Manifest::parse_json(manifest_text).unwrap();
    let mut posix = Runtime::new(&m, wasm, RuntimeOpts::new(&sb)).unwrap();
    let err = posix.fork().err().expect("posix fork must fail");
    assert!(err.to_string().contains("step-core"), "{}", err);

    // A child forked from another parent cannot be committed into this one.
    let mut a = hello_runtime(&sb);
    a.boot();
    a.pump();
    let mut b = hello_runtime(&sb);
    b.boot();
    b.pump();
    let foreign = b.fork().unwrap();
    let err = a
        .commit_from(foreign)
        .err()
        .expect("foreign commit must fail");
    assert!(
        err.to_string().contains("not forked from this process"),
        "{}",
        err
    );

    let _ = std::fs::remove_dir_all(&sb);
}
