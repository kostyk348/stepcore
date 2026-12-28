//! gfx2d runtime tests on the `gfx_probe` step-core fixture (docs/ABI.md §10):
//! profile requirement, sink dispatch, limits, ABI faults, replay with sink.

use std::fs;
use std::path::PathBuf;

use stepcore_abi::gfx::{GfxCmd, OP_CLEAR, OP_PRESENT, OP_RECT, OP_SPRITE, OP_TEXT};
use stepcore_abi::Manifest;
use stepcore_rt::{GfxSink, HostConfig, Runtime, RuntimeOpts};

const WASM: &[u8] = include_bytes!("fixtures/gfx_probe.wasm");

fn manifest(profiles: &str) -> Manifest {
    let json = format!(
        r#"{{
  "name": "gfxprobe", "version": "0.1.0", "abi": "1.0", "personality": "step",
  "entry": "gfx_probe.wasm", "profiles": [{profiles}], "optional_profiles": [],
  "allow_paths": ["."], "allow_net": [],
  "budget": {{ "mem_bytes": 4194304, "step_us": 1000 }}
}}"#
    );
    Manifest::parse_json(&json).unwrap()
}

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "stepcore-gfx-test-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[derive(Default, Debug, PartialEq)]
struct MockSink {
    size: (u32, u32),
    textures: Vec<(u32, u16, u16, Vec<u8>)>,
    destroyed: Vec<u32>,
    frames: Vec<Vec<GfxCmd>>,
    presents: u64,
}

impl GfxSink for MockSink {
    fn create_texture(&mut self, handle: u32, w: u16, h: u16, rgba: &[u8]) -> Result<(), String> {
        self.textures.push((handle, w, h, rgba.to_vec()));
        Ok(())
    }
    fn destroy_texture(&mut self, handle: u32) {
        self.destroyed.push(handle);
    }
    fn draw_frame(&mut self, cmds: &[GfxCmd], _now_ms: u64) -> Result<bool, String> {
        let presented = cmds.iter().any(|c| c.op == OP_PRESENT);
        if presented {
            self.presents += 1;
        }
        self.frames.push(cmds.to_vec());
        Ok(presented)
    }
    fn size(&self) -> (u32, u32) {
        self.size
    }
}

fn make_rt(m: &Manifest, sb: &PathBuf, sink: Option<MockSink>) -> Runtime {
    let opts = RuntimeOpts::new(sb.clone());
    let mut rt = Runtime::new(m, WASM, opts).unwrap();
    if let Some(s) = sink {
        rt.attach_gfx(Box::new(s));
    }
    rt.boot();
    rt.pump();
    rt
}

fn logs(rt: &Runtime) -> String {
    rt.host
        .logs
        .iter()
        .map(|(_, m)| m.as_str())
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn required_gfx_profile_is_refused_without_sink() {
    let sb = tmp("nosink");
    let m = manifest("\"core\", \"gfx2d\"");
    let mut rt = make_rt(&m, &sb, None);
    assert!(
        rt.fault.as_deref().unwrap_or("").contains("E-PROFILE"),
        "fault={:?}",
        rt.fault
    );
    let _ = fs::remove_dir_all(&sb);
}

#[test]
fn gfx_effects_dispatch_to_sink_and_reply_correctly() {
    let sb = tmp("dispatch");
    let m = manifest("\"core\", \"gfx2d\"");
    let mut rt = make_rt(
        &m,
        &sb,
        Some(MockSink {
            size: (320, 200),
            ..Default::default()
        }),
    );
    // no fault, and IN_BOOT advertised gfx2d (probe would otherwise just run;
    // the effects below prove the sink is wired).
    assert_eq!(rt.fault, None);

    rt.push_text("size");
    rt.pump();
    rt.push_text("upload");
    rt.pump();
    rt.push_text("frame");
    rt.pump();
    rt.push_text("destroy");
    rt.pump();

    let l = logs(&rt);
    assert!(
        l.contains("ok req=1 len=8"),
        "size reply missing in {:?}",
        l
    );
    assert!(
        l.contains("ok req=2 len=0"),
        "texture reply missing in {:?}",
        l
    );
    assert_eq!(rt.fault, None, "fault={:?}", rt.fault);

    let _ = fs::remove_dir_all(&sb);
}

#[test]
fn sink_records_textures_frames_and_destroy() {
    let sb = tmp("records");
    let m = manifest("\"core\", \"gfx2d\"");
    let opts = RuntimeOpts::new(sb.clone());
    let mut rt = Runtime::new(&m, WASM, opts).unwrap();
    let shared = std::rc::Rc::new(std::cell::RefCell::new(MockSink {
        size: (320, 200),
        ..Default::default()
    }));
    struct SharedSink(std::rc::Rc<std::cell::RefCell<MockSink>>);
    impl GfxSink for SharedSink {
        fn create_texture(&mut self, h: u32, w: u16, hh: u16, rgba: &[u8]) -> Result<(), String> {
            self.0.borrow_mut().create_texture(h, w, hh, rgba)
        }
        fn destroy_texture(&mut self, h: u32) {
            self.0.borrow_mut().destroy_texture(h)
        }
        fn draw_frame(&mut self, cmds: &[GfxCmd], now: u64) -> Result<bool, String> {
            self.0.borrow_mut().draw_frame(cmds, now)
        }
        fn size(&self) -> (u32, u32) {
            self.0.borrow().size()
        }
    }
    rt.attach_gfx(Box::new(SharedSink(shared.clone())));
    rt.boot();
    rt.pump();
    assert_eq!(rt.fault, None, "boot fault={:?}", rt.fault);
    assert!(
        rt.host.trace.records.len() >= 2,
        "boot input+effects recorded"
    );

    rt.push_text("size");
    rt.pump();
    rt.push_text("upload");
    rt.pump();
    rt.push_text("frame");
    rt.pump();
    rt.push_text("destroy");
    rt.pump();
    assert_eq!(rt.fault, None, "fault={:?}", rt.fault);

    let l = logs(&rt);
    assert!(l.contains("ok req=1 len=8"), "size reply: {:?}", l);
    assert!(l.contains("ok req=2 len=0"), "texture reply: {:?}", l);

    let mock = shared.borrow();
    assert_eq!(mock.textures.len(), 1);
    assert_eq!(
        (mock.textures[0].0, mock.textures[0].1, mock.textures[0].2),
        (1, 2, 2)
    );
    assert_eq!(
        &mock.textures[0].3[..4],
        &[255, 0, 0, 255],
        "first pixel red"
    );
    assert_eq!(mock.frames.len(), 1, "one frame dispatched");
    let ops: Vec<u16> = mock.frames[0].iter().map(|c| c.op).collect();
    assert_eq!(ops, vec![OP_CLEAR, OP_RECT, OP_SPRITE, OP_TEXT, OP_PRESENT]);
    assert_eq!(mock.destroyed, vec![1]);
    assert_eq!(mock.presents, 1);
    let _ = fs::remove_dir_all(&sb);
}

#[test]
fn texture_limit_denied_and_bad_payloads_fault() {
    let sb = tmp("limits");
    let m = manifest("\"core\", \"gfx2d\"");

    // 1025 px wide texture -> denied (code 3), no fault
    let mut rt = make_rt(&m, &sb, Some(MockSink::default()));
    rt.push_text("upload-big");
    rt.pump();
    assert_eq!(rt.fault, None, "fault={:?}", rt.fault);
    let l = logs(&rt);
    assert!(
        l.contains("err req=1 code=3"),
        "big texture must be denied: {:?}",
        l
    );
    drop(rt);

    // malformed frame -> E-ABI fault
    let mut rt = make_rt(&m, &sb, Some(MockSink::default()));
    rt.push_text("bad-frame");
    rt.pump();
    assert!(
        rt.fault.as_deref().unwrap_or("").contains("E-ABI"),
        "bad frame must fault E-ABI, got {:?}",
        rt.fault
    );
    drop(rt);

    // malformed texture payload -> E-ABI fault
    let mut rt = make_rt(&m, &sb, Some(MockSink::default()));
    rt.push_text("bad-create");
    rt.pump();
    assert!(
        rt.fault.as_deref().unwrap_or("").contains("E-ABI"),
        "bad create must fault E-ABI, got {:?}",
        rt.fault
    );
    let _ = fs::remove_dir_all(&sb);
}

#[test]
fn replay_with_sink_reproduces_textures_and_frames() {
    let sb = tmp("replay");
    let m = manifest("\"core\", \"gfx2d\"");
    let opts = RuntimeOpts::new(sb.clone());
    let mut rt = Runtime::new(&m, WASM, opts).unwrap();
    let shared = std::rc::Rc::new(std::cell::RefCell::new(MockSink {
        size: (320, 200),
        ..Default::default()
    }));
    struct SharedSink2(std::rc::Rc<std::cell::RefCell<MockSink>>);
    impl GfxSink for SharedSink2 {
        fn create_texture(&mut self, h: u32, w: u16, hh: u16, rgba: &[u8]) -> Result<(), String> {
            self.0.borrow_mut().create_texture(h, w, hh, rgba)
        }
        fn destroy_texture(&mut self, h: u32) {
            self.0.borrow_mut().destroy_texture(h)
        }
        fn draw_frame(&mut self, cmds: &[GfxCmd], now: u64) -> Result<bool, String> {
            self.0.borrow_mut().draw_frame(cmds, now)
        }
        fn size(&self) -> (u32, u32) {
            self.0.borrow().size()
        }
    }
    rt.attach_gfx(Box::new(SharedSink2(shared.clone())));
    rt.boot();
    rt.pump();
    rt.push_text("upload");
    rt.pump();
    rt.push_text("frame");
    rt.pump();
    assert_eq!(rt.fault, None);
    let trace = rt.host.trace.clone();
    let expected_frames = shared.borrow().frames.clone();
    let expected_textures = shared.borrow().textures.clone();
    drop(rt);

    // replay into a fresh sink
    let replay_shared = std::rc::Rc::new(std::cell::RefCell::new(MockSink {
        size: (320, 200),
        ..Default::default()
    }));
    struct SharedSink3(std::rc::Rc<std::cell::RefCell<MockSink>>);
    impl GfxSink for SharedSink3 {
        fn create_texture(&mut self, h: u32, w: u16, hh: u16, rgba: &[u8]) -> Result<(), String> {
            self.0.borrow_mut().create_texture(h, w, hh, rgba)
        }
        fn destroy_texture(&mut self, h: u32) {
            self.0.borrow_mut().destroy_texture(h)
        }
        fn draw_frame(&mut self, cmds: &[GfxCmd], now: u64) -> Result<bool, String> {
            self.0.borrow_mut().draw_frame(cmds, now)
        }
        fn size(&self) -> (u32, u32) {
            self.0.borrow().size()
        }
    }
    let opts = RuntimeOpts::new(tmp("replay2"));
    let rep = Runtime::replay_with_gfx(
        &m,
        WASM,
        &trace,
        opts,
        Some(Box::new(SharedSink3(replay_shared.clone()))),
    )
    .unwrap();
    assert!(rep.matched, "replay mismatch: {:?}", rep.first_mismatch);
    let rs = replay_shared.borrow();
    assert_eq!(
        rs.textures, expected_textures,
        "textures reproduced on replay"
    );
    assert_eq!(rs.frames, expected_frames, "frames reproduced on replay");
    let _ = fs::remove_dir_all(&sb);
}

#[test]
fn gfx_frame_is_optional_profile_when_declared_optional() {
    // "optional_profiles": ["gfx2d"] + no sink: app runs, frames ignored, no fault
    let json = r#"{
  "name": "gfxprobe", "version": "0.1.0", "abi": "1.0", "personality": "step",
  "entry": "gfx_probe.wasm", "profiles": ["core"], "optional_profiles": ["gfx2d"],
  "allow_paths": ["."], "allow_net": [],
  "budget": { "mem_bytes": 4194304, "step_us": 1000 }
}"#;
    let m = Manifest::parse_json(json).unwrap();
    let sb = tmp("optional");
    let mut rt = make_rt(&m, &sb, None);
    rt.push_text("frame");
    rt.pump();
    rt.push_text("upload");
    rt.pump();
    assert_eq!(
        rt.fault, None,
        "optional gfx degrades, fault={:?}",
        rt.fault
    );
    let l = logs(&rt);
    assert!(
        l.contains("err req=1 code=6"),
        "upload without sink -> unsupported: {:?}",
        l
    );
    let _ = fs::remove_dir_all(&sb);
}
