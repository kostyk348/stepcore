//! Test suite: fixture tests (clang-compiled C), hand-built binary tests for
//! features clang doesn't emit by default, parser rejection tests, and a
//! deterministic parser fuzzer.

use super::*;

// ---------------------------------------------------------------------------
// Fixtures (committed, rebuilt by rebuild-fixtures.sh)
// ---------------------------------------------------------------------------

const ARITH: &[u8] = include_bytes!("../tests/fixtures/arith.wasm");
const MEMORY: &[u8] = include_bytes!("../tests/fixtures/memory.wasm");
const GLOBALS: &[u8] = include_bytes!("../tests/fixtures/globals.wasm");
const INDIRECT: &[u8] = include_bytes!("../tests/fixtures/indirect.wasm");
const BULK: &[u8] = include_bytes!("../tests/fixtures/bulk.wasm");
const IMPORT_RET: &[u8] = include_bytes!("../tests/fixtures/import_ret.wasm");
const IMPORT_SUSPEND: &[u8] = include_bytes!("../tests/fixtures/import_suspend.wasm");
const TRAPS: &[u8] = include_bytes!("../tests/fixtures/traps.wasm");

const ALL_FIXTURES: &[&[u8]] = &[
    ARITH,
    MEMORY,
    GLOBALS,
    INDIRECT,
    BULK,
    IMPORT_RET,
    IMPORT_SUSPEND,
    TRAPS,
];

// ---------------------------------------------------------------------------
// Test hosts
// ---------------------------------------------------------------------------

struct NoHost;

impl Host for NoHost {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        _args: &[Val],
        _memory: &mut [u8],
    ) -> Result<HostAction, Trap> {
        Err(Trap::new(format!(
            "test host: unexpected import {}.{}",
            module, name
        )))
    }
}

/// Host that returns kind-dependent i32 results and records calls.
#[derive(Default)]
struct RetHost {
    calls: Vec<(String, String, Vec<Val>)>,
}

impl Host for RetHost {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[Val],
        _memory: &mut [u8],
    ) -> Result<HostAction, Trap> {
        self.calls
            .push((module.to_string(), name.to_string(), args.to_vec()));
        let a = args.first().and_then(|v| v.as_i32()).unwrap_or(0);
        let b = args.get(1).and_then(|v| v.as_i32()).unwrap_or(0);
        let c = args.get(2).and_then(|v| v.as_i32()).unwrap_or(0);
        let val = if module == "sc" && name == "sys" {
            match a {
                1 => b + c,
                2 => b - c,
                3 => b.wrapping_mul(c),
                _ => 0,
            }
        } else {
            0
        };
        Ok(HostAction::Return(vec![Val::I32(val)]))
    }
}

#[derive(Clone)]
enum Script {
    Ret(Vec<Val>),
    Suspend,
}

/// Host driven by a fixed script; once exhausted it repeats the last entry.
struct ScriptHost {
    script: Vec<Script>,
    idx: usize,
    calls: Vec<(String, String, Vec<Val>)>,
}

impl ScriptHost {
    fn new(script: Vec<Script>) -> ScriptHost {
        ScriptHost {
            script,
            idx: 0,
            calls: Vec::new(),
        }
    }
}

impl Host for ScriptHost {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[Val],
        _memory: &mut [u8],
    ) -> Result<HostAction, Trap> {
        self.calls
            .push((module.to_string(), name.to_string(), args.to_vec()));
        let i = self.idx.min(self.script.len().saturating_sub(1));
        self.idx += 1;
        match &self.script[i] {
            Script::Ret(v) => Ok(HostAction::Return(v.clone())),
            Script::Suspend => Ok(HostAction::Suspend),
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn i32v(v: i32) -> Val {
    Val::I32(v)
}

fn call_i32(inst: &mut Instance, export: &str, args: &[Val]) -> Result<i32, Trap> {
    let mut h = NoHost;
    match inst.call(export, args, &mut h, None)? {
        CallOutcome::Returned(v) => match v.as_slice() {
            [Val::I32(x)] => Ok(*x),
            other => Err(Trap::new(format!("expected one i32, got {:?}", other))),
        },
        other => Err(Trap::new(format!("expected Returned, got {:?}", other))),
    }
}

fn call_i64(inst: &mut Instance, export: &str, args: &[Val]) -> Result<i64, Trap> {
    let mut h = NoHost;
    match inst.call(export, args, &mut h, None)? {
        CallOutcome::Returned(v) => match v.as_slice() {
            [Val::I64(x)] => Ok(*x),
            other => Err(Trap::new(format!("expected one i64, got {:?}", other))),
        },
        other => Err(Trap::new(format!("expected Returned, got {:?}", other))),
    }
}

fn call_f32(inst: &mut Instance, export: &str, args: &[Val]) -> Result<f32, Trap> {
    let mut h = NoHost;
    match inst.call(export, args, &mut h, None)? {
        CallOutcome::Returned(v) => match v.as_slice() {
            [Val::F32(x)] => Ok(*x),
            other => Err(Trap::new(format!("expected one f32, got {:?}", other))),
        },
        other => Err(Trap::new(format!("expected Returned, got {:?}", other))),
    }
}

fn call_f64(inst: &mut Instance, export: &str, args: &[Val]) -> Result<f64, Trap> {
    let mut h = NoHost;
    match inst.call(export, args, &mut h, None)? {
        CallOutcome::Returned(v) => match v.as_slice() {
            [Val::F64(x)] => Ok(*x),
            other => Err(Trap::new(format!("expected one f64, got {:?}", other))),
        },
        other => Err(Trap::new(format!("expected Returned, got {:?}", other))),
    }
}

fn call_host_i32(
    inst: &mut Instance,
    host: &mut dyn Host,
    export: &str,
    args: &[Val],
) -> Result<i32, Trap> {
    match inst.call(export, args, host, None)? {
        CallOutcome::Returned(v) => match v.as_slice() {
            [Val::I32(x)] => Ok(*x),
            other => Err(Trap::new(format!("expected one i32, got {:?}", other))),
        },
        other => Err(Trap::new(format!("expected Returned, got {:?}", other))),
    }
}

fn call_void(inst: &mut Instance, export: &str, args: &[Val]) -> Result<(), Trap> {
    let mut h = NoHost;
    match inst.call(export, args, &mut h, None)? {
        CallOutcome::Returned(v) if v.is_empty() => Ok(()),
        other => Err(Trap::new(format!("expected no results, got {:?}", other))),
    }
}

fn instantiate(bytes: &[u8]) -> Result<Instance, Trap> {
    let m = Module::parse(bytes)?;
    let mut h = NoHost;
    Instance::instantiate(m, &mut h)
}

fn instantiate_with(bytes: &[u8], host: &mut dyn Host) -> Result<Instance, Trap> {
    let m = Module::parse(bytes)?;
    Instance::instantiate(m, host)
}

/// Drive a call that may yield on the op budget or suspend on imports until it
/// returns. `resolve` supplies values for each suspension.
fn drive(
    inst: &mut Instance,
    export: &str,
    args: &[Val],
    host: &mut dyn Host,
    budget: Option<u64>,
    resolve: &mut dyn FnMut() -> Vec<Val>,
) -> Result<(Vec<Val>, usize, usize), Trap> {
    let mut yields = 0usize;
    let mut suspends = 0usize;
    let mut out = inst.call(export, args, host, budget)?;
    loop {
        match out {
            CallOutcome::Yielded => {
                assert!(
                    !inst.is_suspended(),
                    "yielded instance must not report suspended"
                );
                yields += 1;
                out = inst.resume(&[], host, budget)?;
            }
            CallOutcome::Suspended => {
                assert!(
                    inst.is_suspended(),
                    "suspended instance must report suspended"
                );
                suspends += 1;
                let vals = resolve();
                out = inst.resume(&vals, host, budget)?;
            }
            CallOutcome::Returned(v) => return Ok((v, yields, suspends)),
        }
    }
}

// ---------------------------------------------------------------------------
// Fixture: arith.c
// ---------------------------------------------------------------------------

fn int_ops_rs(a: i32, b: i32) -> i32 {
    let ua = a as u32;
    let ub = (b as u32) | 1;
    let mut r = a
        .wrapping_add(b)
        .wrapping_mul(3)
        .wrapping_sub(a.wrapping_sub(b));
    r ^= ((ua / ub) as i32).wrapping_add((ua % ub) as i32);
    r = r.wrapping_add((a / (b | 1)).wrapping_add(a % (b | 1)));
    r = r.wrapping_add(
        a.wrapping_shl((b & 7) as u32)
            .wrapping_add(a >> 3)
            .wrapping_add((ua >> 2) as i32),
    );
    r = r.wrapping_add(((ua << 3) | (ua >> 29)) as i32);
    r = r.wrapping_add((a & b) | (a ^ 0x0f0f));
    r
}

fn l_ops_rs(a: i64, b: i64) -> i64 {
    let mut r = a.wrapping_mul(b);
    let d = b | 1;
    r ^= (a / d).wrapping_add(a % d);
    r = r
        .wrapping_add(((a as u64) >> 3) as i64)
        .wrapping_add(a >> 5);
    r = r.wrapping_add((((a as u64) | 1).leading_zeros()) as i64);
    r = r.wrapping_add((a as u64).count_ones() as i64);
    let ub = (b as u64) | 1;
    r = r.wrapping_add(((a as u64) / ub) as i64);
    r = r.wrapping_add(((a as u64) % ub) as i64);
    r = r.wrapping_add(a.wrapping_shl(7) ^ (a >> 11));
    r
}

fn f_ops_rs(a: f32, b: f32) -> f32 {
    let mut r = a * b + a / (b + 100.0);
    r += a - b;
    r = r.floor() + (r * 0.5).ceil() + (r * 0.25).trunc() + (-r).abs();
    r += a.copysign(b);
    r
}

fn d_ops_rs(a: f64, b: f64) -> f64 {
    let mut r = a * b - a / (b + 100.0);
    r += r.abs().sqrt();
    r += r.floor() + r.ceil() + r.trunc();
    r += a.copysign(b);
    r
}

#[test]
fn arith_fixture_integer_and_float_ops() {
    let mut inst = instantiate(ARITH).expect("arith instantiates");
    assert_eq!(call_i32(&mut inst, "sum_to", &[i32v(100)]), Ok(5050));
    assert_eq!(call_i32(&mut inst, "sum_to", &[i32v(0)]), Ok(0));
    assert_eq!(call_i32(&mut inst, "fib", &[i32v(20)]), Ok(6765));
    assert_eq!(call_i64(&mut inst, "fact", &[i32v(10)]), Ok(3628800));
    assert_eq!(
        call_i64(&mut inst, "fact", &[i32v(20)]),
        Ok(2432902008176640000)
    );

    for &(a, b) in &[
        (7, 3),
        (-123, 17),
        (1_000_003, 5),
        (i32::MIN + 1, 2),
        (123456, -345),
    ] {
        assert_eq!(
            call_i32(&mut inst, "int_ops", &[i32v(a), i32v(b)]),
            Ok(int_ops_rs(a, b)),
            "int_ops({}, {})",
            a,
            b
        );
    }

    for &a in &[1, 8, 0x8000_0000u32 as i32, -1, 0x1234_5678] {
        let u = (a as u32) | 1;
        let expected = (u.leading_zeros() as i32) * 100
            + (u.trailing_zeros() as i32) * 10
            + (a as u32).count_ones() as i32;
        assert_eq!(call_i32(&mut inst, "bitops", &[i32v(a)]), Ok(expected));
    }

    for &(a, b) in &[
        (1234567890123i64, 987654321i64),
        (-42, 7),
        (1 << 40, -3),
        (i64::MIN / 4, 5),
    ] {
        assert_eq!(
            call_i64(&mut inst, "l_ops", &[Val::I64(a), Val::I64(b)]),
            Ok(l_ops_rs(a, b)),
            "l_ops({}, {})",
            a,
            b
        );
    }

    for &(a, b) in &[(1i64, 2i64), (-5, 3), (7, 7), (i64::MIN, i64::MAX)] {
        let expected = (a < b) as i32
            + (a <= b) as i32 * 2
            + ((a as u64) > (b as u64)) as i32 * 4
            + ((a as u64) >= (b as u64)) as i32 * 8
            + (a == b) as i32 * 16
            + (a != b) as i32 * 32;
        assert_eq!(
            call_i32(&mut inst, "l_cmp", &[Val::I64(a), Val::I64(b)]),
            Ok(expected)
        );
    }
    for &(a, b) in &[(1i32, 2i32), (-5, 3), (7, 7), (i32::MIN, i32::MAX)] {
        let expected = (a < b) as i32
            + (a <= b) as i32 * 2
            + ((a as u32) > (b as u32)) as i32 * 4
            + ((a as u32) >= (b as u32)) as i32 * 8
            + (a == b) as i32 * 16
            + (a != b) as i32 * 32;
        assert_eq!(
            call_i32(&mut inst, "i_cmp", &[i32v(a), i32v(b)]),
            Ok(expected)
        );
    }

    for &(a, b) in &[(2.5f32, -1.25f32), (-3.75, 4.5), (0.0, -2.0)] {
        assert_eq!(
            call_f32(&mut inst, "f_ops", &[Val::F32(a), Val::F32(b)]),
            Ok(f_ops_rs(a, b)),
            "f_ops({}, {})",
            a,
            b
        );
    }
    assert_eq!(
        call_f32(&mut inst, "f_sqrt", &[Val::F32(2.25), Val::F32(9.0)]),
        Ok(12.75)
    );

    for &(a, b) in &[(1.5f64, 2.25f64), (-4.0, 3.5), (0.125, -0.5)] {
        assert_eq!(
            call_f64(&mut inst, "d_ops", &[Val::F64(a), Val::F64(b)]),
            Ok(d_ops_rs(a, b)),
            "d_ops({}, {})",
            a,
            b
        );
    }

    for x in [2.5f64, 3.5, -2.5, 0.5, -0.5, 7.0, 0.0] {
        let r = call_f64(&mut inst, "d_nearest", &[Val::F64(x)]).unwrap();
        assert_eq!(r, x.round_ties_even(), "d_nearest({})", x);
        assert_eq!(r.is_sign_negative(), x.round_ties_even().is_sign_negative());
    }
    for x in [2.5f32, 3.5, -2.5, 0.5, -0.5] {
        let r = call_f32(&mut inst, "f_nearest", &[Val::F32(x)]).unwrap();
        assert_eq!(r, x.round_ties_even(), "f_nearest({})", x);
    }

    assert_eq!(call_i32(&mut inst, "d_conv", &[Val::F64(3.9)]), Ok(3));
    assert_eq!(call_i32(&mut inst, "d_conv", &[Val::F64(-3.9)]), Ok(-3));
    assert_eq!(call_i32(&mut inst, "d_conv_u", &[Val::F64(25.7)]), Ok(25));
    assert_eq!(
        call_i64(&mut inst, "l_conv", &[Val::F64(-9000000000.5)]),
        Ok(-9000000000)
    );
    assert_eq!(
        call_f64(&mut inst, "d_from_l", &[Val::I64(-1234567890123)]),
        Ok(-1234567890123.0)
    );
    assert_eq!(
        call_f32(&mut inst, "f_from_l", &[Val::I64(1 << 40)]),
        Ok((1u64 << 40) as f32)
    );
    assert_eq!(
        call_f64(&mut inst, "d_from_ul", &[Val::I64(-1)]),
        Ok(18446744073709551615.0)
    );
    assert_eq!(call_f64(&mut inst, "f_to_d", &[Val::F32(1.5)]), Ok(1.5));
    assert_eq!(call_f32(&mut inst, "d_to_f", &[Val::F64(1.25)]), Ok(1.25));
    assert_eq!(
        call_i32(&mut inst, "reinterpret", &[Val::F32(1.0)]),
        Ok(0x3F80_0000)
    );
    assert_eq!(
        call_f32(&mut inst, "from_bits", &[i32v(0x3F80_0000)]),
        Ok(1.0)
    );
    assert_eq!(
        call_i64(&mut inst, "reinterpret64", &[Val::F64(1.0)]),
        Ok(0x3FF0_0000_0000_0000)
    );

    // NaN comparisons
    let nan = f64::NAN;
    assert_eq!(
        call_i32(&mut inst, "f_cmp", &[Val::F64(nan), Val::F64(1.0)]),
        Ok(0 + 2)
    );
    assert_eq!(
        call_i32(&mut inst, "f_cmp", &[Val::F64(2.0), Val::F64(1.0)]),
        Ok(0 + 2 + 0 + 0 + 16 + 32)
    );
}

// ---------------------------------------------------------------------------
// Fixture: globals.c (clang lowers these statics to linear memory + data segments)
// ---------------------------------------------------------------------------

#[test]
fn globals_fixture_statics_and_data_segments() {
    let m = Module::parse(GLOBALS).expect("globals parses");
    assert_eq!(m.memory_limits(), (2, None));
    assert_eq!(m.initial_pages(), 2);
    assert_eq!(m.export("memory"), Some(&ExportKind::Memory));
    let mut inst = instantiate(GLOBALS).expect("globals instantiates");
    assert_eq!(call_i32(&mut inst, "get_counter", &[]), Ok(5));
    assert_eq!(call_i32(&mut inst, "bump", &[i32v(3)]), Ok(8));
    assert_eq!(call_i32(&mut inst, "get_counter", &[]), Ok(8));
    call_void(&mut inst, "set_counter", &[i32v(100)]).unwrap();
    assert_eq!(call_i32(&mut inst, "get_counter", &[]), Ok(100));
    assert_eq!(call_i64(&mut inst, "get_wide", &[]), Ok(1234567890123 + 42));
    call_void(&mut inst, "set_wide", &[Val::I64(77)]).unwrap();
    assert_eq!(call_i64(&mut inst, "get_wide", &[]), Ok(77 + 42));
    assert_eq!(call_f32(&mut inst, "get_fconst", &[]), Ok(1.5));
    assert_eq!(call_f64(&mut inst, "get_dconst", &[]), Ok(-2.25));
}

// ---------------------------------------------------------------------------
// Fixture: memory.c
// ---------------------------------------------------------------------------

fn bytes_to_i32(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[test]
fn memory_fixture_loads_stores_and_grow_limits() {
    let m = Module::parse(MEMORY).expect("memory parses");
    assert_eq!(m.memory_limits(), (2, Some(4)));
    assert_eq!(m.initial_pages(), 2);
    let mut inst = instantiate(MEMORY).expect("memory instantiates");
    assert_eq!(inst.memory_pages(), 2);
    assert_eq!(inst.memory().len(), 2 * 65536);
    assert!(!inst.is_suspended());
    // An instantiated module is idle: resume without a call is an error.
    let mut h = NoHost;
    assert!(inst.resume(&[], &mut h, None).is_err());

    // i32 store/load
    assert_eq!(
        call_i32(&mut inst, "st_ld", &[i32v(0), i32v(-123456)]),
        Ok(-123456)
    );
    // st_ld writes at buf+off and loads back; find buf base from exported bytes:
    // Using load/store relative to buf, check the raw bytes by locating -123456.
    let needle = (-123456i32).to_le_bytes();
    let pos = inst
        .memory()
        .windows(4)
        .position(|w| w == needle)
        .expect("stored bytes visible");
    // Now verify sized loads/stores at offsets relative to buf (off = 0 == buf).
    let base = pos;
    // st8 at off 0 writes the lowest byte of buf[0..4], i.e. memory[base]
    call_void(&mut inst, "st8", &[i32v(0), i32v(0x80)]).unwrap();
    assert_eq!(inst.memory()[base], 0x80);
    assert_eq!(call_i32(&mut inst, "ld8s", &[i32v(0)]), Ok(-128));
    assert_eq!(call_i32(&mut inst, "ld8u", &[i32v(0)]), Ok(128));
    call_void(&mut inst, "st16", &[i32v(2), i32v(0x8001)]).unwrap();
    assert_eq!(
        call_i32(&mut inst, "ld16s", &[i32v(2)]),
        Ok(0x8001u16 as i16 as i32)
    );
    assert_eq!(call_i32(&mut inst, "ld16u", &[i32v(2)]), Ok(0x8001));
    assert_eq!(call_i32(&mut inst, "ld16s", &[i32v(2)]), Ok(-32767));
    // i64 store/load and stores of narrower widths.
    call_void(
        &mut inst,
        "st64",
        &[i32v(8), Val::I64(0x0102_0304_0506_0708)],
    )
    .unwrap();
    assert_eq!(
        call_i64(&mut inst, "ld64", &[i32v(8)]),
        Ok(0x0102_0304_0506_0708)
    );
    assert_eq!(
        inst.memory()[base + 8..base + 16],
        [0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]
    );
    call_void(&mut inst, "st64_32", &[i32v(16), Val::I64(0x1_2345_6789)]).unwrap();
    assert_eq!(bytes_to_i32(inst.memory(), base + 16), 0x2345_6789);

    // sum_bytes over memory
    call_void(&mut inst, "st8", &[i32v(0), i32v(1)]).unwrap();
    call_void(&mut inst, "st8", &[i32v(1), i32v(2)]).unwrap();
    call_void(&mut inst, "st8", &[i32v(2), i32v(1)]).unwrap();
    assert_eq!(call_i32(&mut inst, "sum_bytes", &[i32v(0), i32v(3)]), Ok(4));

    // memory.size / memory.grow within and beyond the declared max of 4 pages.
    assert_eq!(call_i32(&mut inst, "mem_size", &[]), Ok(2));
    assert_eq!(call_i32(&mut inst, "mem_grow", &[i32v(1)]), Ok(2));
    assert_eq!(inst.memory_pages(), 3);
    assert_eq!(inst.memory().len(), 3 * 65536);
    assert_eq!(call_i32(&mut inst, "mem_size", &[]), Ok(3));
    assert_eq!(call_i32(&mut inst, "mem_grow", &[i32v(2)]), Ok(-1)); // 3+2 > 4
    assert_eq!(inst.memory_pages(), 3);
    assert_eq!(call_i32(&mut inst, "mem_grow", &[i32v(1)]), Ok(3));
    assert_eq!(inst.memory_pages(), 4);
    assert_eq!(call_i32(&mut inst, "mem_grow", &[i32v(1)]), Ok(-1));
    assert_eq!(call_i32(&mut inst, "mem_grow", &[i32v(0)]), Ok(4));
    assert_eq!(call_i32(&mut inst, "mem_grow", &[i32v(-1)]), Ok(-1));
    assert_eq!(inst.memory_pages(), 4);

    // Out-of-bounds accesses trap (~4GiB address and just past the end).
    let err = call_i32(&mut inst, "load_abs", &[i32v(-4)]).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{}", err);
    let err = call_i32(&mut inst, "load_abs", &[i32v(4 * 65536 - 2)]).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{}", err);
    let err = call_void(&mut inst, "store_abs", &[i32v(4 * 65536), i32v(1)]).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{}", err);
    // Last valid word still works.
    call_void(&mut inst, "store_abs", &[i32v(4 * 65536 - 4), i32v(42)]).unwrap();
    assert_eq!(
        call_i32(&mut inst, "load_abs", &[i32v(4 * 65536 - 4)]),
        Ok(42)
    );
    // After traps the instance is usable.
    assert_eq!(call_i32(&mut inst, "mem_size", &[]), Ok(4));

    // Argument type checking at the call boundary.
    let err = inst
        .call("st_ld", &[Val::F32(0.0), i32v(0)], &mut h, None)
        .unwrap_err();
    assert!(err.message.contains("expected i32"));
    let err = inst.call("st_ld", &[i32v(0)], &mut h, None).unwrap_err();
    assert!(err.message.contains("expected 2"));
    let err = inst.call("nosuch", &[], &mut h, None).unwrap_err();
    assert!(err.message.contains("unknown export"));
    let err = inst.call("memory", &[], &mut h, None).unwrap_err();
    assert!(err.message.contains("not a function"));
}

#[test]
fn memory_mut_is_zero_copy() {
    let mut inst = instantiate(MEMORY).unwrap();
    let before = call_i32(&mut inst, "sum_bytes", &[i32v(0), i32v(1)]).unwrap();
    // Write through memory_mut at the buf base (located by writing via wasm first).
    call_i32(&mut inst, "st_ld", &[i32v(0), i32v(0)]).unwrap();
    let pos = inst
        .memory()
        .windows(4)
        .position(|w| w == [0, 0, 0, 0] && w.as_ptr() != inst.memory().as_ptr())
        .unwrap_or(0);
    let _ = pos;
    // Simpler: write at the address where st8 lands by comparing effect.
    call_void(&mut inst, "st8", &[i32v(0), i32v(9)]).unwrap();
    let base = inst.memory().iter().position(|&b| b == 9).unwrap();
    inst.memory_mut()[base] = 5;
    assert_eq!(call_i32(&mut inst, "sum_bytes", &[i32v(0), i32v(1)]), Ok(5));
    assert_ne!(before, 5);
}

// ---------------------------------------------------------------------------
// Fixture: indirect.c
// ---------------------------------------------------------------------------

#[test]
fn indirect_fixture_table_dispatch() {
    let m = Module::parse(INDIRECT).expect("indirect parses");
    assert_eq!(m.export("call_fn"), Some(&ExportKind::Func(0)));
    assert!(m
        .exports()
        .iter()
        .any(|(n, k)| n == "memory" && *k == ExportKind::Memory));
    let mut inst = instantiate(INDIRECT).expect("indirect instantiates");
    assert_eq!(call_i32(&mut inst, "call_fn", &[i32v(0), i32v(5)]), Ok(6));
    assert_eq!(call_i32(&mut inst, "call_fn", &[i32v(1), i32v(5)]), Ok(10));
    assert_eq!(call_i32(&mut inst, "call_fn", &[i32v(2), i32v(5)]), Ok(2));
    assert_eq!(
        call_i32(&mut inst, "call_fn", &[i32v(3), i32v(5)]),
        Ok(5 ^ 0x55)
    );
    assert_eq!(call_i32(&mut inst, "call_fn", &[i32v(-1), i32v(5)]), Ok(-1));
    assert_eq!(call_i32(&mut inst, "call_fn", &[i32v(4), i32v(5)]), Ok(-1));
    assert_eq!(
        call_i32(&mut inst, "call_bin", &[i32v(0), i32v(4), i32v(3)]),
        Ok(43)
    );
    assert_eq!(
        call_i32(&mut inst, "call_bin", &[i32v(1), i32v(4), i32v(3)]),
        Ok(1)
    );
    let err = call_i32(&mut inst, "call_null", &[i32v(1)]).unwrap_err();
    assert!(err.message.contains("uninitialized element"), "{}", err);
    // Usable afterwards.
    assert_eq!(call_i32(&mut inst, "call_fn", &[i32v(0), i32v(1)]), Ok(2));
}

// ---------------------------------------------------------------------------
// Fixture: bulk.c
// ---------------------------------------------------------------------------

#[test]
fn bulk_fixture_memcpy_memset() {
    let mut inst = instantiate(BULK).expect("bulk instantiates");
    for i in 0..16 {
        call_void(&mut inst, "set_a", &[i32v(i), i32v(0x40 + i)]).unwrap();
    }
    assert_eq!(call_i32(&mut inst, "get_a", &[i32v(5)]), Ok(0x45));
    // copy forward
    call_void(&mut inst, "do_copy", &[i32v(32), i32v(0), i32v(16)]).unwrap();
    for i in 0..16 {
        assert_eq!(call_i32(&mut inst, "get_a", &[i32v(32 + i)]), Ok(0x40 + i));
    }
    // overlapping copy (backward region)
    call_void(&mut inst, "do_copy", &[i32v(4), i32v(0), i32v(16)]).unwrap();
    for i in 0..16 {
        assert_eq!(call_i32(&mut inst, "get_a", &[i32v(4 + i)]), Ok(0x40 + i));
    }
    // fill
    call_void(&mut inst, "do_fill", &[i32v(100), i32v(0x7A), i32v(8)]).unwrap();
    for i in 100..108 {
        assert_eq!(call_i32(&mut inst, "get_a", &[i32v(i)]), Ok(0x7A));
    }
    assert_ne!(call_i32(&mut inst, "get_a", &[i32v(108)]), Ok(0x7A));
    // zero-length copy at the end of the buffer does not trap
    call_void(&mut inst, "do_copy", &[i32v(256), i32v(0), i32v(0)]).unwrap();
}

// ---------------------------------------------------------------------------
// Fixture: import_ret.c
// ---------------------------------------------------------------------------

#[test]
fn import_return_fixture() {
    let m = Module::parse(IMPORT_RET).expect("import_ret parses");
    assert_eq!(m.imports().len(), 1);
    let imp = &m.imports()[0];
    assert_eq!(imp.module, "sc");
    assert_eq!(imp.name, "sys");
    assert_eq!(imp.params, vec![ValType::I32, ValType::I32, ValType::I32]);
    assert_eq!(imp.results, vec![ValType::I32]);

    let mut host = RetHost::default();
    let mut inst = instantiate_with(IMPORT_RET, &mut host).expect("instantiates");
    assert_eq!(
        call_host_i32(&mut inst, &mut host, "run", &[i32v(10)]),
        Ok(10 + 2 + 5)
    );
    assert_eq!(
        call_host_i32(&mut inst, &mut host, "sum_two", &[i32v(7), i32v(3)]),
        Ok(2 * 3)
    );
    assert_eq!(host.calls.len(), 3);
    assert_eq!(
        host.calls[0],
        (
            "sc".to_string(),
            "sys".to_string(),
            vec![i32v(1), i32v(10), i32v(2)]
        )
    );
    assert_eq!(host.calls[1].2, vec![i32v(1), i32v(7), i32v(3)]);
    assert_eq!(host.calls[2].2, vec![i32v(2), i32v(3), i32v(7)]);

    // Host errors propagate as traps.
    struct FailHost;
    impl Host for FailHost {
        fn call(
            &mut self,
            _m: &str,
            _n: &str,
            _a: &[Val],
            _mem: &mut [u8],
        ) -> Result<HostAction, Trap> {
            Err(Trap::new("host failure"))
        }
    }
    let mut fail = instantiate_with(IMPORT_RET, &mut FailHost).unwrap();
    let mut h = FailHost;
    let err = fail.call("run", &[i32v(0)], &mut h, None).unwrap_err();
    assert!(err.message.contains("host failure"));
    // After a trap the instance is clean and callable again.
    let err = fail.call("run", &[i32v(0)], &mut h, None).unwrap_err();
    assert!(err.message.contains("host failure"));

    // Wrong result arity/type from host is a trap.
    struct BadHost;
    impl Host for BadHost {
        fn call(
            &mut self,
            _m: &str,
            _n: &str,
            _a: &[Val],
            _mem: &mut [u8],
        ) -> Result<HostAction, Trap> {
            Ok(HostAction::Return(vec![Val::I64(1)]))
        }
    }
    let mut bad = instantiate_with(IMPORT_RET, &mut BadHost).unwrap();
    let err = bad.call("run", &[i32v(1)], &mut BadHost, None).unwrap_err();
    assert!(err.message.contains("i32"), "{}", err);
}

// ---------------------------------------------------------------------------
// Fixture: import_suspend.c
// ---------------------------------------------------------------------------

#[test]
fn import_suspend_fixture_suspend_and_resume() {
    let m = Module::parse(IMPORT_SUSPEND).expect("import_suspend parses");
    assert_eq!(m.imports().len(), 1);
    assert_eq!(m.imports()[0].module, "sc");
    assert_eq!(m.imports()[0].name, "sys");

    // probe(x) = sys(2, x, 0) * 2 + 1
    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
    let mut nohost = NoHost;
    let out = inst.call("probe", &[i32v(10)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    assert!(inst.is_suspended());
    // A new call while suspended is an error and does not disturb the stack.
    let err = inst.call("probe", &[i32v(1)], &mut host, None).unwrap_err();
    assert!(err.message.contains("suspended") || err.message.contains("resume"));
    assert!(inst.is_suspended());
    let out = inst.resume(&[i32v(21)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(43)]));
    assert!(!inst.is_suspended());
    assert_eq!(
        host.calls,
        vec![(
            "sc".to_string(),
            "sys".to_string(),
            vec![i32v(2), i32v(10), i32v(0)]
        )]
    );
    // resume when idle is an error
    assert!(inst.resume(&[], &mut nohost, None).is_err());

    // twice(x) = sys(3, x, 0) + sys(4, x, 0): two suspensions in one frame.
    let mut host = ScriptHost::new(vec![Script::Suspend, Script::Suspend]);
    let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
    let out = inst.call("twice", &[i32v(9)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    let out = inst.resume(&[i32v(5)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    assert!(inst.is_suspended());
    let out = inst.resume(&[i32v(8)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(13)]));
    assert_eq!(host.calls.len(), 2);
    assert_eq!(host.calls[0].2, vec![i32v(3), i32v(9), i32v(0)]);
    assert_eq!(host.calls[1].2, vec![i32v(4), i32v(9), i32v(0)]);

    // loop_sys(n) accumulates n import results; each import suspends.
    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
    let out = inst.call("loop_sys", &[i32v(3)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    let out = inst.resume(&[i32v(0)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    let out = inst.resume(&[i32v(10)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    let out = inst.resume(&[i32v(20)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(30)]));
    assert_eq!(host.calls.len(), 3);
    assert_eq!(host.calls[0].2, vec![i32v(5), i32v(0), i32v(0)]);
    assert_eq!(host.calls[1].2, vec![i32v(5), i32v(1), i32v(0)]);
    assert_eq!(host.calls[2].2, vec![i32v(5), i32v(2), i32v(0)]);

    // Resume result arity/type validation: mismatch traps and clears state.
    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
    let out = inst.call("probe", &[i32v(4)], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Suspended);
    let err = inst.resume(&[], &mut nohost, None).unwrap_err();
    assert!(err.message.contains("resume results"));
    assert!(!inst.is_suspended());
    let err = inst.resume(&[i32v(1)], &mut nohost, None).unwrap_err();
    assert!(err.message.contains("not suspended"));
    // Still callable from scratch.
    let mut host2 = ScriptHost::new(vec![Script::Ret(vec![i32v(11)])]);
    let mut inst2 = instantiate_with(IMPORT_SUSPEND, &mut host2).unwrap();
    assert_eq!(
        call_host_i32(&mut inst2, &mut host2, "probe", &[i32v(0)]),
        Ok(23)
    );

    // Type mismatch on resume.
    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
    assert_eq!(
        inst.call("probe", &[i32v(0)], &mut host, None).unwrap(),
        CallOutcome::Suspended
    );
    let err = inst.resume(&[Val::I64(1)], &mut nohost, None).unwrap_err();
    assert!(err.message.contains("resume results"));
    assert!(!inst.is_suspended());
}

// ---------------------------------------------------------------------------
// Yield / op budget tests
// ---------------------------------------------------------------------------

#[test]
fn yield_fixture_loop_and_recursion() {
    let mut inst = instantiate(ARITH).unwrap();
    let mut host = NoHost;
    let sum = call_i32(&mut inst, "sum_to", &[i32v(300)]).unwrap();
    assert_eq!(sum, 45150);

    // Yield with max_ops, then resume until done.
    let mut yields = 0;
    let mut out = inst
        .call("sum_to", &[i32v(300)], &mut host, Some(97))
        .unwrap();
    while let CallOutcome::Yielded = out {
        yields += 1;
        // While yielded, a new call is an error.
        let err = inst
            .call("sum_to", &[i32v(1)], &mut host, None)
            .unwrap_err();
        assert!(err.message.contains("resume"));
        // Results supplied to a yielded call are rejected (state kept).
        let err = inst.resume(&[i32v(1)], &mut host, Some(97)).unwrap_err();
        assert!(err.message.contains("no results"));
        out = inst.resume(&[], &mut host, Some(97)).unwrap();
    }
    assert_eq!(out, CallOutcome::Returned(vec![i32v(45150)]));
    assert!(yields > 10, "expected many yields, got {}", yields);
    assert!(!inst.is_suspended());

    // max_ops = Some(0) yields immediately before executing anything.
    let out = inst.call("fib", &[i32v(5)], &mut host, Some(0)).unwrap();
    assert_eq!(out, CallOutcome::Yielded);
    let out = inst.resume(&[], &mut host, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(5)]));

    // Recursion across yields.
    let out = inst.call("fib", &[i32v(12)], &mut host, Some(13)).unwrap();
    let mut out = out;
    let mut n = 0;
    while out == CallOutcome::Yielded {
        n += 1;
        out = inst.resume(&[], &mut host, Some(13)).unwrap();
    }
    assert_eq!(out, CallOutcome::Returned(vec![i32v(144)]));
    assert!(n > 0);

    // Unlimited budget never yields.
    let mut h = NoHost;
    let out = inst.call("fib", &[i32v(15)], &mut h, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(610)]));
}

#[test]
fn suspend_resume_at_any_instruction_matches_unlimited() {
    let mut host = NoHost;
    // Reference results.
    let mut inst = instantiate(ARITH).unwrap();
    let fib_ref = call_i32(&mut inst, "fib", &[i32v(9)]).unwrap();
    let sum_ref = call_i32(&mut inst, "sum_to", &[i32v(40)]).unwrap();
    let ops_ref = call_i32(&mut inst, "int_ops", &[i32v(1234), i32v(77)]).unwrap();
    assert_eq!(fib_ref, 34);
    assert_eq!(sum_ref, 820);

    for budget in [1u64, 2, 3, 5, 7, 11, 64] {
        let mut inst = instantiate(ARITH).unwrap();
        // Alternate Yielded / resume(&[]) until done.
        let (v, yields, suspends) = drive(
            &mut inst,
            "fib",
            &[i32v(9)],
            &mut host,
            Some(budget),
            &mut Vec::new,
        )
        .unwrap();
        assert_eq!(v, vec![i32v(fib_ref)], "fib budget {}", budget);
        assert_eq!(suspends, 0);
        assert!(yields > 0);

        let (v, _, _) = drive(
            &mut inst,
            "sum_to",
            &[i32v(40)],
            &mut host,
            Some(budget),
            &mut Vec::new,
        )
        .unwrap();
        assert_eq!(v, vec![i32v(sum_ref)], "sum budget {}", budget);

        let (v, _, _) = drive(
            &mut inst,
            "int_ops",
            &[i32v(1234), i32v(77)],
            &mut host,
            Some(budget),
            &mut Vec::new,
        )
        .unwrap();
        assert_eq!(v, vec![i32v(ops_ref)], "int_ops budget {}", budget);
    }

    // Memory + table + bulk fixtures under a tiny budget.
    let mut inst = instantiate(MEMORY).unwrap();
    let (v, yields, _) = drive(
        &mut inst,
        "sum_bytes",
        &[i32v(0), i32v(128)],
        &mut host,
        Some(1),
        &mut Vec::new,
    )
    .unwrap();
    assert_eq!(v, vec![i32v(0)]);
    assert!(yields > 50);

    let mut inst = instantiate(INDIRECT).unwrap();
    let (v, yields, _) = drive(
        &mut inst,
        "call_fn",
        &[i32v(1), i32v(21)],
        &mut host,
        Some(2),
        &mut Vec::new,
    )
    .unwrap();
    assert_eq!(v, vec![i32v(42)]);
    assert!(yields > 0);

    let mut inst = instantiate(BULK).unwrap();
    let (v, yields, _) = drive(
        &mut inst,
        "do_fill",
        &[i32v(0), i32v(0x55), i32v(64)],
        &mut host,
        Some(3),
        &mut Vec::new,
    )
    .unwrap();
    assert!(v.is_empty());
    assert!(yields > 0);
    assert_eq!(call_i32(&mut inst, "get_a", &[i32v(63)]), Ok(0x55));
}

#[test]
fn yield_and_suspend_interleaved() {
    // With a budget of 1, the import suspend and the op-budget yield interleave
    // while frames and the pending import stay intact.
    for budget in [1u64, 2, 5] {
        let mut host = ScriptHost::new(vec![Script::Suspend]);
        let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
        let inject = vec![11i32, 22, 33];
        let mut idx = 0usize;
        let mut resolve = || {
            let v = inject[idx.min(inject.len() - 1)];
            idx += 1;
            vec![i32v(v)]
        };
        let (v, yields, suspends) = drive(
            &mut inst,
            "loop_sys",
            &[i32v(3)],
            &mut host,
            Some(budget),
            &mut resolve,
        )
        .unwrap();
        assert_eq!(v, vec![i32v(11 + 22 + 33)], "budget {}", budget);
        assert_eq!(suspends, 3);
        assert!(yields > 0);
    }

    // probe across a yield then suspend then yield.
    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let mut inst = instantiate_with(IMPORT_SUSPEND, &mut host).unwrap();
    let (v, yields, suspends) = drive(
        &mut inst,
        "probe",
        &[i32v(5)],
        &mut host,
        Some(1),
        &mut || vec![i32v(9)],
    )
    .unwrap();
    assert_eq!(v, vec![i32v(19)]);
    assert_eq!(suspends, 1);
    assert!(yields >= 2);
}

// ---------------------------------------------------------------------------
// Fixture: traps.c
// ---------------------------------------------------------------------------

#[test]
fn traps_fixture() {
    let mut inst = instantiate(TRAPS).expect("traps instantiates");
    assert_eq!(call_i32(&mut inst, "do_trap", &[i32v(0)]), Ok(7));
    let err = call_i32(&mut inst, "do_trap", &[i32v(1)]).unwrap_err();
    assert!(err.message.contains("unreachable"), "{}", err);
    assert_eq!(call_i32(&mut inst, "do_trap", &[i32v(0)]), Ok(7));

    // Division traps.
    let err = call_i32(&mut inst, "div_s", &[i32v(1), i32v(0)]).unwrap_err();
    assert!(err.message.contains("divide by zero"), "{}", err);
    let err = call_i32(&mut inst, "div_s", &[i32v(i32::MIN), i32v(-1)]).unwrap_err();
    assert!(err.message.contains("overflow"), "{}", err);
    assert_eq!(call_i32(&mut inst, "div_s", &[i32v(7), i32v(2)]), Ok(3));
    assert_eq!(call_i32(&mut inst, "div_s", &[i32v(-7), i32v(2)]), Ok(-3));
    assert_eq!(call_i32(&mut inst, "rem_s", &[i32v(7), i32v(2)]), Ok(1));
    assert_eq!(call_i32(&mut inst, "rem_s", &[i32v(-7), i32v(2)]), Ok(-1));
    assert_eq!(
        call_i32(&mut inst, "rem_s", &[i32v(i32::MIN), i32v(-1)]),
        Ok(0)
    );
    let err = call_i32(&mut inst, "rem_s", &[i32v(1), i32v(0)]).unwrap_err();
    assert!(err.message.contains("divide by zero"));
    assert_eq!(
        call_i32(&mut inst, "div_u", &[i32v(-1), i32v(2)]),
        Ok(0x7fff_ffff)
    );
    let err = call_i32(&mut inst, "div_u", &[i32v(1), i32v(0)]).unwrap_err();
    assert!(err.message.contains("divide by zero"));

    // OOB memory.
    let err = call_i32(&mut inst, "load_abs", &[i32v(-1)]).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{}", err);

    // Recursive function (the hand-built module below tests the 4096-frame limit).
    assert_eq!(call_i32(&mut inst, "rec", &[i32v(0)]), Ok(0));
    assert_eq!(call_i32(&mut inst, "rec", &[i32v(100)]), Ok(100));

    // Float-to-int conversion in range (clang emits a range guard around
    // i32.trunc_f64_s for C casts; trapping conversions are tested on the
    // hand-built module below).
    assert_eq!(call_i32(&mut inst, "trunc_big", &[Val::F64(3.9)]), Ok(3));
    assert_eq!(call_i32(&mut inst, "trunc_big", &[Val::F64(-3.9)]), Ok(-3));
    assert_eq!(
        call_i32(&mut inst, "trunc_big", &[Val::F64(-2147483648.0)]),
        Ok(i32::MIN)
    );
    assert_eq!(
        call_i32(&mut inst, "trunc_big", &[Val::F64(2147483647.9)]),
        Ok(i32::MAX)
    );
}

// ---------------------------------------------------------------------------
// Tiny wasm binary builder for hand-written test modules
// ---------------------------------------------------------------------------

mod wb {
    pub const I32: u8 = 0x7F;
    pub const I64: u8 = 0x7E;
    pub const F32: u8 = 0x7D;
    pub const F64: u8 = 0x7C;

    pub fn uleb(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                return out;
            }
        }
    }

    pub fn sleb(mut v: i64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            let done = (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                return out;
            }
        }
    }

    pub fn vec(items: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = uleb(items.len() as u64);
        for i in items {
            out.extend(i);
        }
        out
    }

    pub fn sec(id: u8, payload: Vec<u8>) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(uleb(payload.len() as u64));
        out.extend(payload);
        out
    }

    pub fn str_name(s: &str) -> Vec<u8> {
        let mut out = uleb(s.len() as u64);
        out.extend(s.as_bytes());
        out
    }

    pub fn functype(params: &[u8], results: &[u8]) -> Vec<u8> {
        let mut out = vec![0x60];
        out.extend(uleb(params.len() as u64));
        out.extend(params);
        out.extend(uleb(results.len() as u64));
        out.extend(results);
        out
    }

    pub fn body(locals: &[(u32, u8)], code: &[u8]) -> Vec<u8> {
        let mut b = uleb(locals.len() as u64);
        for (n, t) in locals {
            b.extend(uleb(*n as u64));
            b.push(*t);
        }
        b.extend_from_slice(code);
        b.push(0x0B);
        let mut out = uleb(b.len() as u64);
        out.extend(b);
        out
    }

    pub fn limits(min: u32, max: Option<u32>) -> Vec<u8> {
        match max {
            None => {
                let mut o = vec![0x00];
                o.extend(uleb(min as u64));
                o
            }
            Some(m) => {
                let mut o = vec![0x01];
                o.extend(uleb(min as u64));
                o.extend(uleb(m as u64));
                o
            }
        }
    }

    pub fn export(name: &str, kind: u8, idx: u32) -> Vec<u8> {
        let mut o = str_name(name);
        o.push(kind);
        o.extend(uleb(idx as u64));
        o
    }

    pub fn module(sections: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        for s in sections {
            out.extend_from_slice(s);
        }
        out
    }
}

use wb::{F32, F64, I32, I64};

// ---------------------------------------------------------------------------
// Hand-built module: globals (mutable + immutable), exports, start function
// ---------------------------------------------------------------------------

fn feat_globals_bytes() -> Vec<u8> {
    let types = wb::sec(
        1,
        wb::vec(vec![
            wb::functype(&[], &[I32]),    // t0 ()->i32
            wb::functype(&[I32], &[I32]), // t1 (i32)->i32
            wb::functype(&[], &[]),       // t2 ()->()
        ]),
    );
    // f0: get, f1: set, f2: imm, f3: start
    let funcs = wb::sec(
        3,
        wb::vec(vec![wb::uleb(0), wb::uleb(1), wb::uleb(0), wb::uleb(2)]),
    );
    let mut g0 = vec![I32, 0x01, 0x41];
    g0.extend(wb::sleb(5));
    g0.push(0x0B);
    let mut g1 = vec![I32, 0x00, 0x41];
    g1.extend(wb::sleb(42));
    g1.push(0x0B);
    let mut g2 = vec![I64, 0x01, 0x42];
    g2.extend(wb::sleb(-7));
    g2.push(0x0B);
    let mut g3 = vec![F64, 0x01, 0x44];
    g3.extend(2.5f64.to_bits().to_le_bytes());
    g3.push(0x0B);
    let globals = wb::sec(6, wb::vec(vec![g0, g1, g2, g3]));
    let exports = wb::sec(
        7,
        wb::vec(vec![
            wb::export("get", 0, 0),
            wb::export("set", 0, 1),
            wb::export("imm", 0, 2),
            wb::export("g0", 3, 0),
            wb::export("g2", 3, 2),
        ]),
    );
    let start = wb::sec(8, wb::uleb(3));
    let code = wb::sec(
        10,
        wb::vec(vec![
            wb::body(&[], &[0x23, 0x00]),                         // global.get 0
            wb::body(&[], &[0x20, 0x00, 0x24, 0x00, 0x23, 0x00]), // set then get
            wb::body(&[], &[0x23, 0x01]),                         // global.get 1
            wb::body(
                &[],
                &[0x23, 0x00, 0x41, 0x0A, 0x6A, 0x24, 0x00], // g0 += 10
            ),
        ]),
    );
    wb::module(&[types, funcs, globals, exports, start, code])
}

#[test]
fn hand_globals_start_and_exports() {
    let bytes = feat_globals_bytes();
    let m = Module::parse(&bytes).expect("parse feat_globals");
    assert_eq!(m.exports().len(), 5);
    assert_eq!(m.export("get"), Some(&ExportKind::Func(0)));
    assert_eq!(m.export("g0"), Some(&ExportKind::Global(0)));
    assert_eq!(m.export("g2"), Some(&ExportKind::Global(2)));
    assert_eq!(m.export("set"), Some(&ExportKind::Func(1)));
    assert_eq!(m.memory_limits(), (0, None));
    let mut inst = instantiate(&bytes).expect("instantiate feat_globals");
    // start function added 10 to global 0 (was 5).
    assert_eq!(call_i32(&mut inst, "get", &[]), Ok(15));
    assert_eq!(call_i32(&mut inst, "set", &[i32v(100)]), Ok(100));
    assert_eq!(call_i32(&mut inst, "get", &[]), Ok(100));
    assert_eq!(call_i32(&mut inst, "set", &[i32v(-5)]), Ok(-5));
    assert_eq!(call_i32(&mut inst, "imm", &[]), Ok(42));
    assert!(inst.memory().is_empty());
    assert_eq!(inst.memory_pages(), 0);

    // Fresh instantiation re-runs start from the original initializer.
    let mut inst2 = instantiate(&bytes).unwrap();
    assert_eq!(call_i32(&mut inst2, "get", &[]), Ok(15));
}

// ---------------------------------------------------------------------------
// Hand-built module: passive/active data, memory.init, data.drop, copy, fill
// ---------------------------------------------------------------------------

fn feat_memory_bytes() -> Vec<u8> {
    let types = wb::sec(
        1,
        wb::vec(vec![
            wb::functype(&[], &[]),              // t0
            wb::functype(&[I32, I32, I32], &[]), // t1
            wb::functype(&[], &[I32]),           // t2
            wb::functype(&[I32], &[I32]),        // t3
        ]),
    );
    // 0 init(t1, seg0), 1 drop(t0), 2 init_active(t1, seg1), 3 copy(t1),
    // 4 fill(t1), 5 size(t2), 6 grow(t3)
    let funcs = wb::sec(
        3,
        wb::vec(vec![
            wb::uleb(1),
            wb::uleb(0),
            wb::uleb(1),
            wb::uleb(1),
            wb::uleb(1),
            wb::uleb(2),
            wb::uleb(3),
        ]),
    );
    let memory = wb::sec(5, wb::vec(vec![wb::limits(1, Some(2))]));
    let exports = wb::sec(
        7,
        wb::vec(vec![
            wb::export("init", 0, 0),
            wb::export("drop", 0, 1),
            wb::export("init_active", 0, 2),
            wb::export("copy", 0, 3),
            wb::export("fill", 0, 4),
            wb::export("size", 0, 5),
            wb::export("grow", 0, 6),
            wb::export("memory", 2, 0),
        ]),
    );
    let datacount = wb::sec(12, wb::uleb(2));
    let code = wb::sec(
        10,
        wb::vec(vec![
            wb::body(
                &[],
                &[0x20, 0x00, 0x20, 0x01, 0x20, 0x02, 0xFC, 0x08, 0x00, 0x00],
            ),
            wb::body(&[], &[0xFC, 0x09, 0x00]),
            wb::body(
                &[],
                &[0x20, 0x00, 0x20, 0x01, 0x20, 0x02, 0xFC, 0x08, 0x01, 0x00],
            ),
            wb::body(
                &[],
                &[0x20, 0x00, 0x20, 0x01, 0x20, 0x02, 0xFC, 0x0A, 0x00, 0x00],
            ),
            wb::body(&[], &[0x20, 0x00, 0x20, 0x01, 0x20, 0x02, 0xFC, 0x0B, 0x00]),
            wb::body(&[], &[0x3F, 0x00]),
            wb::body(&[], &[0x20, 0x00, 0x40, 0x00]),
        ]),
    );
    let mut seg0 = vec![0x01];
    seg0.extend(wb::uleb(5));
    seg0.extend(b"hello");
    let mut seg1 = vec![0x00, 0x41];
    seg1.extend(wb::sleb(10));
    seg1.push(0x0B);
    seg1.push(0x02);
    seg1.extend(b"AB");
    let data = wb::sec(11, wb::vec(vec![seg0, seg1]));
    wb::module(&[types, funcs, memory, exports, datacount, code, data])
}

#[test]
fn hand_memory_init_data_drop_copy_fill() {
    let bytes = feat_memory_bytes();
    let m = Module::parse(&bytes).expect("parse feat_memory");
    assert_eq!(m.memory_limits(), (1, Some(2)));
    assert_eq!(m.initial_pages(), 1);
    assert_eq!(m.export("memory"), Some(&ExportKind::Memory));
    let mut inst = instantiate(&bytes).expect("instantiate feat_memory");
    assert_eq!(inst.memory_pages(), 1);
    // Active data segment 1 was copied at instantiate.
    assert_eq!(&inst.memory()[10..12], b"AB");
    assert_eq!(&inst.memory()[0..5], &[0, 0, 0, 0, 0]);

    // Passive segment: memory.init from it.
    call_void(&mut inst, "init", &[i32v(0), i32v(1), i32v(3)]).unwrap();
    assert_eq!(&inst.memory()[0..3], b"ell");

    // Active segments are dropped after instantiation.
    let err = call_void(&mut inst, "init_active", &[i32v(0), i32v(0), i32v(2)]).unwrap_err();
    assert!(err.message.contains("data segment"), "{}", err);
    // Zero-length init from a dropped segment is allowed.
    call_void(&mut inst, "init_active", &[i32v(99), i32v(0), i32v(0)]).unwrap();

    // memory.copy, including overlapping ranges.
    call_void(&mut inst, "copy", &[i32v(20), i32v(0), i32v(3)]).unwrap();
    assert_eq!(&inst.memory()[20..23], b"ell");
    call_void(&mut inst, "fill", &[i32v(60), i32v(0x42), i32v(8)]).unwrap();
    assert_eq!(&inst.memory()[60..68], &[0x42u8; 8]);
    // Overlapping forward copy: memmove semantics (source bytes taken before overwrite).
    call_void(&mut inst, "copy", &[i32v(61), i32v(60), i32v(8)]).unwrap();
    assert_eq!(&inst.memory()[60..69], &[0x42u8; 9]);
    // Overlapping backward copy.
    call_void(&mut inst, "fill", &[i32v(50), i32v(0x42), i32v(19)]).unwrap();
    call_void(&mut inst, "copy", &[i32v(50), i32v(51), i32v(8)]).unwrap();
    assert_eq!(&inst.memory()[50..69], &[0x42u8; 19]);
    assert_eq!(inst.memory()[49], 0);

    // Out-of-bounds variants trap.
    let err = call_void(&mut inst, "copy", &[i32v(65535), i32v(0), i32v(2)]).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{}", err);
    let err = call_void(&mut inst, "fill", &[i32v(65534), i32v(0), i32v(3)]).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{}", err);
    let err = call_void(&mut inst, "init", &[i32v(0), i32v(4), i32v(2)]).unwrap_err();
    assert!(err.message.contains("data segment"), "{}", err);
    let err = call_void(&mut inst, "init", &[i32v(65535), i32v(0), i32v(2)]).unwrap_err();
    assert!(err.message.contains("memory"), "{}", err);

    // memory.grow bounded by max 2 pages.
    assert_eq!(call_i32(&mut inst, "size", &[]), Ok(1));
    assert_eq!(call_i32(&mut inst, "grow", &[i32v(1)]), Ok(1));
    assert_eq!(call_i32(&mut inst, "size", &[]), Ok(2));
    assert_eq!(call_i32(&mut inst, "grow", &[i32v(1)]), Ok(-1));
    assert_eq!(call_i32(&mut inst, "grow", &[i32v(0)]), Ok(2));
    assert_eq!(call_i32(&mut inst, "grow", &[i32v(-2)]), Ok(-1));
    assert_eq!(inst.memory_pages(), 2);
    // Newly grown memory is zeroed.
    let page1 = 65536;
    assert_eq!(inst.memory()[page1], 0);
    call_void(&mut inst, "fill", &[i32v(page1 as i32), i32v(7), i32v(16)]).unwrap();
    assert_eq!(&inst.memory()[page1..page1 + 16], &[7u8; 16]);

    // data.drop: after dropping, init traps unless len == 0; drop twice is fine.
    call_void(&mut inst, "drop", &[]).unwrap();
    let err = call_void(&mut inst, "init", &[i32v(0), i32v(0), i32v(1)]).unwrap_err();
    assert!(err.message.contains("data segment"), "{}", err);
    call_void(&mut inst, "drop", &[]).unwrap();
    call_void(&mut inst, "init", &[i32v(0), i32v(0), i32v(0)]).unwrap();
}

// ---------------------------------------------------------------------------
// Hand-built module: float min/max/nearest + saturating truncations
// ---------------------------------------------------------------------------

fn feat_float_bytes() -> Vec<u8> {
    let types = wb::sec(
        1,
        wb::vec(vec![
            wb::functype(&[F32], &[F32]),      // t0 unary f32
            wb::functype(&[F32, F32], &[F32]), // t1 bin f32
            wb::functype(&[F64], &[F64]),      // t2 unary f64
            wb::functype(&[F64, F64], &[F64]), // t3 bin f64
            wb::functype(&[F32], &[I32]),      // t4 f32 -> i32
            wb::functype(&[F64], &[I32]),      // t5 f64 -> i32
            wb::functype(&[F32], &[I64]),      // t6 f32 -> i64
            wb::functype(&[F64], &[I64]),      // t7 f64 -> i64
        ]),
    );
    // 0 min32 bin f32, 1 max32, 2 nearest32 un f32, 3 min64, 4 max64,
    // 5 nearest64, 6..13 sat conversions.
    let funcs = wb::sec(
        3,
        wb::vec(vec![
            wb::uleb(1),
            wb::uleb(1),
            wb::uleb(0),
            wb::uleb(3),
            wb::uleb(3),
            wb::uleb(2),
            wb::uleb(4),
            wb::uleb(4),
            wb::uleb(5),
            wb::uleb(5),
            wb::uleb(6),
            wb::uleb(6),
            wb::uleb(7),
            wb::uleb(7),
        ]),
    );
    let exports = wb::sec(
        7,
        wb::vec(vec![
            wb::export("min32", 0, 0),
            wb::export("max32", 0, 1),
            wb::export("nearest32", 0, 2),
            wb::export("min64", 0, 3),
            wb::export("max64", 0, 4),
            wb::export("nearest64", 0, 5),
            wb::export("sat_i32_f32_s", 0, 6),
            wb::export("sat_i32_f32_u", 0, 7),
            wb::export("sat_i32_f64_s", 0, 8),
            wb::export("sat_i32_f64_u", 0, 9),
            wb::export("sat_i64_f32_s", 0, 10),
            wb::export("sat_i64_f32_u", 0, 11),
            wb::export("sat_i64_f64_s", 0, 12),
            wb::export("sat_i64_f64_u", 0, 13),
        ]),
    );
    let u = |a: i32, opcode: u8| wb::body(&[], &[0x20, a as u8, opcode]);
    let code = wb::sec(
        10,
        wb::vec(vec![
            wb::body(&[], &[0x20, 0x00, 0x20, 0x01, 0x96]),
            wb::body(&[], &[0x20, 0x00, 0x20, 0x01, 0x97]),
            u(0, 0x90),
            wb::body(&[], &[0x20, 0x00, 0x20, 0x01, 0xA4]),
            wb::body(&[], &[0x20, 0x00, 0x20, 0x01, 0xA5]),
            u(0, 0x9E),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x00]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x01]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x02]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x03]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x04]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x05]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x06]),
            wb::body(&[], &[0x20, 0x00, 0xFC, 0x07]),
        ]),
    );
    wb::module(&[types, funcs, exports, code])
}

#[test]
fn hand_float_minmax_nearest_and_saturating_trunc() {
    let mut inst = instantiate(&feat_float_bytes()).expect("feat_float instantiates");

    let f32v = |x: f32| Val::F32(x);
    let f64v = |x: f64| Val::F64(x);

    // min/max: NaN propagation, signed zero ordering, ordering.
    assert_eq!(
        call_f32(&mut inst, "min32", &[f32v(1.0), f32v(2.0)]),
        Ok(1.0)
    );
    assert_eq!(
        call_f32(&mut inst, "min32", &[f32v(2.0), f32v(-3.0)]),
        Ok(-3.0)
    );
    let r = call_f32(&mut inst, "min32", &[f32v(f32::NAN), f32v(1.0)]).unwrap();
    assert!(r.is_nan());
    let r = call_f32(&mut inst, "max32", &[f32v(1.0), f32v(f32::NAN)]).unwrap();
    assert!(r.is_nan());
    let r = call_f32(&mut inst, "min32", &[f32v(0.0), f32v(-0.0)]).unwrap();
    assert_eq!(r, 0.0);
    assert!(r.is_sign_negative());
    let r = call_f32(&mut inst, "max32", &[f32v(-0.0), f32v(0.0)]).unwrap();
    assert_eq!(r, 0.0);
    assert!(r.is_sign_positive());
    let r = call_f32(&mut inst, "min32", &[f32v(-0.0), f32v(-0.0)]).unwrap();
    assert!(r.is_sign_negative());

    assert_eq!(
        call_f64(&mut inst, "min64", &[f64v(2.0), f64v(1.0)]),
        Ok(1.0)
    );
    assert_eq!(
        call_f64(&mut inst, "max64", &[f64v(2.0), f64v(7.5)]),
        Ok(7.5)
    );
    let r = call_f64(&mut inst, "min64", &[f64v(f64::NAN), f64v(0.0)]).unwrap();
    assert!(r.is_nan());
    let r = call_f64(&mut inst, "max64", &[f64v(-0.0), f64v(0.0)]).unwrap();
    assert!(r.is_sign_positive());
    let r = call_f64(&mut inst, "min64", &[f64v(0.0), f64v(-0.0)]).unwrap();
    assert!(r.is_sign_negative());

    // nearest = round half to even, sign-preserving.
    for x in [0.5f32, 1.5, 2.5, 3.5, -0.5, -1.5, -2.5, 2.49, -2.51] {
        let r = call_f32(&mut inst, "nearest32", &[f32v(x)]).unwrap();
        assert_eq!(r, x.round_ties_even(), "nearest32({})", x);
        assert_eq!(r.is_sign_negative(), x.round_ties_even().is_sign_negative());
    }
    for x in [0.5f64, 2.5, 3.5, -0.5, -2.5, 1e20] {
        let r = call_f64(&mut inst, "nearest64", &[f64v(x)]).unwrap();
        assert_eq!(r, x.round_ties_even(), "nearest64({})", x);
    }

    // Saturating truncations (0xFC 0..7).
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f32_s", &[f32v(1e30)]),
        Ok(i32::MAX)
    );
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f32_s", &[f32v(-1e30)]),
        Ok(i32::MIN)
    );
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f32_s", &[f32v(f32::NAN)]),
        Ok(0)
    );
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f32_s", &[f32v(f32::INFINITY)]),
        Ok(i32::MAX)
    );
    assert_eq!(call_i32(&mut inst, "sat_i32_f32_s", &[f32v(-3.9)]), Ok(-3));
    assert_eq!(call_i32(&mut inst, "sat_i32_f32_u", &[f32v(-2.0)]), Ok(0));
    assert_eq!(call_i32(&mut inst, "sat_i32_f32_u", &[f32v(1e30)]), Ok(-1)); // u32::MAX
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f32_u", &[f32v(f32::NAN)]),
        Ok(0)
    );
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f64_s", &[f64v(1e300)]),
        Ok(i32::MAX)
    );
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f64_s", &[f64v(-1e300)]),
        Ok(i32::MIN)
    );
    assert_eq!(
        call_i32(&mut inst, "sat_i32_f64_s", &[f64v(f64::NAN)]),
        Ok(0)
    );
    assert_eq!(call_i32(&mut inst, "sat_i32_f64_u", &[f64v(-1.5)]), Ok(0));
    assert_eq!(call_i32(&mut inst, "sat_i32_f64_u", &[f64v(5e9)]), Ok(-1));
    assert_eq!(call_i32(&mut inst, "sat_i32_f64_u", &[f64v(7.9)]), Ok(7));
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f32_s", &[f32v(1e30)]),
        Ok(i64::MAX)
    );
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f32_s", &[f32v(-1e30)]),
        Ok(i64::MIN)
    );
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f32_s", &[f32v(f32::NAN)]),
        Ok(0)
    );
    assert_eq!(call_i64(&mut inst, "sat_i64_f32_u", &[f32v(-1.0)]), Ok(0));
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f32_u", &[f32v(1e30)]),
        Ok(-1) // u64::MAX
    );
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f64_s", &[f64v(1e300)]),
        Ok(i64::MAX)
    );
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f64_s", &[f64v(-1e300)]),
        Ok(i64::MIN)
    );
    assert_eq!(call_i64(&mut inst, "sat_i64_f64_s", &[f64v(-7.9)]), Ok(-7));
    assert_eq!(
        call_i64(&mut inst, "sat_i64_f64_s", &[f64v(f64::NAN)]),
        Ok(0)
    );
    assert_eq!(call_i64(&mut inst, "sat_i64_f64_u", &[f64v(-1e300)]), Ok(0));
    assert_eq!(call_i64(&mut inst, "sat_i64_f64_u", &[f64v(1e300)]), Ok(-1));
}

// ---------------------------------------------------------------------------
// Hand-built module: sign extension, br_table, select, call_indirect traps
// ---------------------------------------------------------------------------

fn feat_misc_bytes() -> Vec<u8> {
    let types = wb::sec(
        1,
        wb::vec(vec![
            wb::functype(&[I32], &[I32]),           // t0
            wb::functype(&[I64], &[I64]),           // t1
            wb::functype(&[I32, I32, I32], &[I32]), // t2
            wb::functype(&[I64], &[I32]),           // t3
            wb::functype(&[I32, I32], &[I32]),      // t4
            wb::functype(&[F64], &[I32]),           // t5
            wb::functype(&[F32], &[I32]),           // t6
            wb::functype(&[F64], &[I64]),           // t7
            wb::functype(&[F32], &[I64]),           // t8
        ]),
    );
    // 0 ext8, 1 ext16, 2 ext64_8, 3 ext64_16, 4 ext64_32, 5 switch, 6 sel,
    // 7 f_inc, 8 f_id, 9 ci, 10 ci_badtype
    let funcs = wb::sec(
        3,
        wb::vec(vec![
            wb::uleb(0),
            wb::uleb(0),
            wb::uleb(1),
            wb::uleb(1),
            wb::uleb(1),
            wb::uleb(0),
            wb::uleb(2),
            wb::uleb(0),
            wb::uleb(0),
            wb::uleb(4),
            wb::uleb(4),
            wb::uleb(5),
            wb::uleb(5),
            wb::uleb(6),
            wb::uleb(6),
            wb::uleb(7),
            wb::uleb(7),
            wb::uleb(8),
            wb::uleb(8),
        ]),
    );
    let table = wb::sec(
        4,
        wb::vec(vec![{
            let mut t = vec![0x70];
            t.extend(wb::limits(3, None));
            t
        }]),
    );
    let exports = wb::sec(
        7,
        wb::vec(vec![
            wb::export("ext8", 0, 0),
            wb::export("ext16", 0, 1),
            wb::export("ext64_8", 0, 2),
            wb::export("ext64_16", 0, 3),
            wb::export("ext64_32", 0, 4),
            wb::export("switch", 0, 5),
            wb::export("sel", 0, 6),
            wb::export("ci", 0, 9),
            wb::export("ci_badtype", 0, 10),
            wb::export("tr_f64_i32_s", 0, 11),
            wb::export("tr_f64_i32_u", 0, 12),
            wb::export("tr_f32_i32_s", 0, 13),
            wb::export("tr_f32_i32_u", 0, 14),
            wb::export("tr_f64_i64_s", 0, 15),
            wb::export("tr_f64_i64_u", 0, 16),
            wb::export("tr_f32_i64_s", 0, 17),
            wb::export("tr_f32_i64_u", 0, 18),
        ]),
    );
    let mut elem = vec![0x00, 0x41]; // flags 0, i32.const
    elem.extend(wb::sleb(0));
    elem.push(0x0B);
    elem.push(0x02);
    elem.push(0x07);
    elem.push(0x08);
    let elems = wb::sec(9, wb::vec(vec![elem]));
    let sw = vec![
        0x02, 0x7F, // block (result i32)
        0x02, 0x40, // block
        0x02, 0x40, // block
        0x02, 0x40, // block
        0x20, 0x00, // local.get 0
        0x0E, 0x03, 0x00, 0x01, 0x02, 0x00, // br_table [0,1,2] default 0
        0x0B, // end
        0x41, 0x0A, 0x0C, 0x02, // i32.const 10; br 2
        0x0B, // end
        0x41, 0x14, 0x0C, 0x01, // i32.const 20; br 1
        0x0B, // end
        0x41, 0x1E, 0x0C, 0x00, // i32.const 30; br 0
        0x0B, // end
    ];
    let code = wb::sec(
        10,
        wb::vec(vec![
            wb::body(&[], &[0x20, 0x00, 0xC0]),
            wb::body(&[], &[0x20, 0x00, 0xC1]),
            wb::body(&[], &[0x20, 0x00, 0xC2]),
            wb::body(&[], &[0x20, 0x00, 0xC3]),
            wb::body(&[], &[0x20, 0x00, 0xC4]),
            wb::body(&[], &sw),
            wb::body(&[], &[0x20, 0x00, 0x20, 0x01, 0x20, 0x02, 0x1B]),
            wb::body(&[], &[0x20, 0x00, 0x41, 0x01, 0x6A]),
            wb::body(&[], &[0x20, 0x00]),
            wb::body(&[], &[0x20, 0x01, 0x20, 0x00, 0x11, 0x00, 0x00]),
            wb::body(&[], &[0x20, 0x01, 0x20, 0x00, 0x11, 0x03, 0x00]),
            wb::body(&[], &[0x20, 0x00, 0xAA]),
            wb::body(&[], &[0x20, 0x00, 0xAB]),
            wb::body(&[], &[0x20, 0x00, 0xA8]),
            wb::body(&[], &[0x20, 0x00, 0xA9]),
            wb::body(&[], &[0x20, 0x00, 0xB0]),
            wb::body(&[], &[0x20, 0x00, 0xB1]),
            wb::body(&[], &[0x20, 0x00, 0xAE]),
            wb::body(&[], &[0x20, 0x00, 0xAF]),
        ]),
    );
    wb::module(&[types, funcs, table, exports, elems, code])
}

#[test]
fn hand_sign_extension_br_table_select_call_indirect() {
    let mut inst = instantiate(&feat_misc_bytes()).expect("feat_misc instantiates");
    assert_eq!(call_i32(&mut inst, "ext8", &[i32v(0x1FF)]), Ok(-1));
    assert_eq!(call_i32(&mut inst, "ext8", &[i32v(0x7F)]), Ok(127));
    assert_eq!(call_i32(&mut inst, "ext8", &[i32v(0x80)]), Ok(-128));
    assert_eq!(call_i32(&mut inst, "ext16", &[i32v(0x1_8000)]), Ok(-32768));
    assert_eq!(call_i32(&mut inst, "ext16", &[i32v(0x7FFF)]), Ok(32767));
    assert_eq!(call_i64(&mut inst, "ext64_8", &[Val::I64(0xFF)]), Ok(-1));
    assert_eq!(
        call_i64(&mut inst, "ext64_16", &[Val::I64(0x8000)]),
        Ok(-32768)
    );
    assert_eq!(
        call_i64(&mut inst, "ext64_32", &[Val::I64(0xFFFF_FFFF)]),
        Ok(-1)
    );
    assert_eq!(
        call_i64(&mut inst, "ext64_32", &[Val::I64(0x7FFF_FFFF)]),
        Ok(0x7FFF_FFFF)
    );

    // br_table dispatch.
    assert_eq!(call_i32(&mut inst, "switch", &[i32v(0)]), Ok(10));
    assert_eq!(call_i32(&mut inst, "switch", &[i32v(1)]), Ok(20));
    assert_eq!(call_i32(&mut inst, "switch", &[i32v(2)]), Ok(30));
    assert_eq!(call_i32(&mut inst, "switch", &[i32v(3)]), Ok(10));
    assert_eq!(call_i32(&mut inst, "switch", &[i32v(-1)]), Ok(10));
    assert_eq!(call_i32(&mut inst, "switch", &[i32v(99)]), Ok(10));

    // select
    assert_eq!(
        call_i32(&mut inst, "sel", &[i32v(7), i32v(9), i32v(1)]),
        Ok(7)
    );
    assert_eq!(
        call_i32(&mut inst, "sel", &[i32v(7), i32v(9), i32v(0)]),
        Ok(9)
    );

    // call_indirect
    assert_eq!(call_i32(&mut inst, "ci", &[i32v(0), i32v(5)]), Ok(6));
    assert_eq!(call_i32(&mut inst, "ci", &[i32v(1), i32v(5)]), Ok(5));
    let err = call_i32(&mut inst, "ci", &[i32v(2), i32v(5)]).unwrap_err();
    assert!(err.message.contains("uninitialized element"), "{}", err);
    let err = call_i32(&mut inst, "ci", &[i32v(100), i32v(5)]).unwrap_err();
    assert!(err.message.contains("undefined element"), "{}", err);
    let err = call_i32(&mut inst, "ci", &[i32v(-1), i32v(5)]).unwrap_err();
    assert!(err.message.contains("undefined element"), "{}", err);
    let err = call_i32(&mut inst, "ci_badtype", &[i32v(0), i32v(5)]).unwrap_err();
    assert!(err.message.contains("type mismatch"), "{}", err);
    // Still usable after traps.
    assert_eq!(call_i32(&mut inst, "ci", &[i32v(1), i32v(8)]), Ok(8));

    // Trapping float-to-int conversions (no guard around these opcodes).
    let nan = f64::NAN;
    for &(name, arg) in &[
        ("tr_f64_i32_s", Val::F64(1e20)),
        ("tr_f64_i32_s", Val::F64(-2147483649.0)),
        ("tr_f64_i32_s", Val::F64(nan)),
        ("tr_f64_i32_u", Val::F64(-1.0)),
        ("tr_f64_i32_u", Val::F64(4294967296.0)),
        ("tr_f64_i64_s", Val::F64(1e30)),
        ("tr_f64_i64_u", Val::F64(-1.5)),
    ] {
        let mut h = NoHost;
        let err = match inst.call(name, &[arg], &mut h, None) {
            Err(e) => e,
            Ok(o) => panic!("{} should trap, got {:?}", name, o),
        };
        assert!(
            err.message.contains("invalid conversion"),
            "{}: {}",
            name,
            err
        );
    }
    for &(name, arg) in &[
        ("tr_f32_i32_s", Val::F32(1e30)),
        ("tr_f32_i32_u", Val::F32(-1.0)),
        ("tr_f32_i64_s", Val::F32(-1e30)),
        ("tr_f32_i64_u", Val::F32(1e30)),
        ("tr_f32_i32_s", Val::F32(f32::NAN)),
    ] {
        let mut h = NoHost;
        let err = match inst.call(name, &[arg], &mut h, None) {
            Err(e) => e,
            Ok(o) => panic!("{} should trap, got {:?}", name, o),
        };
        assert!(
            err.message.contains("invalid conversion"),
            "{}: {}",
            name,
            err
        );
    }
    assert_eq!(
        call_i32(&mut inst, "tr_f64_i32_s", &[Val::F64(-3.9)]),
        Ok(-3)
    );
    assert_eq!(
        call_i32(&mut inst, "tr_f64_i32_u", &[Val::F64(4294967295.5)]),
        Ok(-1)
    );
    assert_eq!(
        call_i32(&mut inst, "tr_f32_i32_s", &[Val::F32(12.75)]),
        Ok(12)
    );
    assert_eq!(
        call_i64(&mut inst, "tr_f64_i64_s", &[Val::F64(-9007199254740993.0)]),
        Ok(-9007199254740992)
    );
    assert_eq!(
        call_i64(&mut inst, "tr_f64_i64_u", &[Val::F64(1e19)]),
        Ok((1e19f64 as u64) as i64)
    );
    assert_eq!(
        call_i64(&mut inst, "tr_f32_i64_s", &[Val::F32(-1024.5)]),
        Ok(-1024)
    );
}

fn feat_rec_bytes() -> Vec<u8> {
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[I32], &[I32])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let exports = wb::sec(7, wb::vec(vec![wb::export("rec", 0, 0)]));
    let code = wb::sec(
        10,
        wb::vec(vec![wb::body(
            &[],
            &[
                0x20, 0x00, // local.get 0
                0x45, // i32.eqz
                0x04, 0x40, // if void
                0x41, 0x00, // i32.const 0
                0x0F, // return
                0x0B, // end if
                0x20, 0x00, 0x41, 0x01, 0x6B, // n - 1
                0x10, 0x00, // call 0
                0x41, 0x01, 0x6A, // + 1
            ],
        )]),
    );
    wb::module(&[types, funcs, exports, code])
}

#[test]
fn hand_call_depth_limit() {
    let mut inst = instantiate(&feat_rec_bytes()).expect("feat_rec instantiates");
    assert_eq!(call_i32(&mut inst, "rec", &[i32v(50)]), Ok(50));
    // rec(n) uses n+1 frames; the limit is 4096 frames.
    assert_eq!(call_i32(&mut inst, "rec", &[i32v(4095)]), Ok(4095));
    let err = call_i32(&mut inst, "rec", &[i32v(4096)]).unwrap_err();
    assert!(err.message.contains("call stack exhausted"), "{}", err);
    let err = call_i32(&mut inst, "rec", &[i32v(100000)]).unwrap_err();
    assert!(err.message.contains("call stack exhausted"), "{}", err);
    assert_eq!(call_i32(&mut inst, "rec", &[i32v(3)]), Ok(3));
}

#[test]
fn hand_start_suspending_import_is_trap() {
    // Import sc.sys () -> i32; start function calls it and drops the result.
    let types = wb::sec(
        1,
        wb::vec(vec![wb::functype(&[], &[I32]), wb::functype(&[], &[])]),
    );
    let imp = {
        let mut i = wb::str_name("sc");
        i.extend(wb::str_name("sys"));
        i.push(0x00);
        i.extend(wb::uleb(0));
        wb::vec(vec![i])
    };
    let imports = wb::sec(2, imp);
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(1)]));
    let start = wb::sec(8, wb::uleb(1));
    let code = wb::sec(10, wb::vec(vec![wb::body(&[], &[0x10, 0x00, 0x1A])]));
    let bytes = wb::module(&[types, imports, funcs, start, code]);

    let m = Module::parse(&bytes).expect("parse start-suspend module");
    assert_eq!(m.imports().len(), 1);
    assert_eq!(m.imports()[0].results, vec![ValType::I32]);

    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let err = Module::parse(&bytes)
        .and_then(|m| Instance::instantiate(m, &mut host))
        .err()
        .expect("instantiate must fail when start suspends");
    assert!(err.message.contains("start function suspended"), "{}", err);
    assert_eq!(host.calls.len(), 1);
}

#[test]
fn hand_start_with_host_return_runs() {
    // Same module but the host returns a value: start completes.
    let types = wb::sec(
        1,
        wb::vec(vec![wb::functype(&[], &[I32]), wb::functype(&[], &[])]),
    );
    let imp = {
        let mut i = wb::str_name("sc");
        i.extend(wb::str_name("sys"));
        i.push(0x00);
        i.extend(wb::uleb(0));
        wb::vec(vec![i])
    };
    let imports = wb::sec(2, imp);
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(1)]));
    let exports = wb::sec(7, wb::vec(vec![wb::export("sys", 0, 0)]));
    let start = wb::sec(8, wb::uleb(1));
    let code = wb::sec(10, wb::vec(vec![wb::body(&[], &[0x10, 0x00, 0x1A])]));
    let bytes = wb::module(&[types, imports, funcs, exports, start, code]);

    let mut host = ScriptHost::new(vec![Script::Ret(vec![i32v(7)])]);
    let mut inst = instantiate_with(&bytes, &mut host).expect("instantiates");
    assert_eq!(host.calls.len(), 1);
    // Exported imported function: call, return path.
    let mut h2 = ScriptHost::new(vec![Script::Ret(vec![i32v(11)])]);
    let out = inst.call("sys", &[], &mut h2, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(11)]));
}

#[test]
fn hand_exported_import_suspend_resume() {
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
    let imp = {
        let mut i = wb::str_name("sc");
        i.extend(wb::str_name("sys"));
        i.push(0x00);
        i.extend(wb::uleb(0));
        wb::vec(vec![i])
    };
    let bytes = wb::module(&[
        types,
        wb::sec(2, imp),
        wb::sec(7, wb::vec(vec![wb::export("sys", 0, 0)])),
    ]);
    let mut host = ScriptHost::new(vec![Script::Suspend]);
    let mut inst = instantiate_with(&bytes, &mut host).unwrap();
    assert_eq!(
        inst.call("sys", &[], &mut host, None).unwrap(),
        CallOutcome::Suspended
    );
    assert!(inst.is_suspended());
    let err = inst.resume(&[Val::I64(1)], &mut NoHost, None).unwrap_err();
    assert!(err.message.contains("resume results"));
    assert_eq!(
        inst.call("sys", &[], &mut host, None).unwrap(),
        CallOutcome::Suspended
    );
    let out = inst.resume(&[i32v(77)], &mut NoHost, None).unwrap();
    assert_eq!(out, CallOutcome::Returned(vec![i32v(77)]));
    assert!(!inst.is_suspended());

    // With a host that returns directly, call returns immediately.
    let mut host = ScriptHost::new(vec![Script::Ret(vec![i32v(5)])]);
    let mut inst = instantiate_with(&bytes, &mut host).unwrap();
    assert_eq!(
        inst.call("sys", &[], &mut host, None).unwrap(),
        CallOutcome::Returned(vec![i32v(5)])
    );
}

#[test]
fn hand_elem_bounds_and_data_bounds_at_instantiate() {
    // Function + table min 1 + element segment at offset 1 with 1 entry: out of bounds.
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let table = wb::sec(
        4,
        wb::vec(vec![{
            let mut t = vec![0x70];
            t.extend(wb::limits(1, None));
            t
        }]),
    );
    let mut elem = vec![0x00, 0x41];
    elem.extend(wb::sleb(1));
    elem.push(0x0B);
    elem.push(0x01);
    elem.push(0x00);
    let bytes = wb::module(&[
        types,
        funcs,
        table,
        wb::sec(9, wb::vec(vec![elem])),
        wb::sec(10, wb::vec(vec![wb::body(&[], &[])])),
    ]);
    let m = Module::parse(&bytes).expect("structurally valid");
    let err = Instance::instantiate(m, &mut NoHost)
        .err()
        .expect("element segment out of bounds at instantiate");
    assert!(err.message.contains("element segment"), "{}", err);

    // Active data beyond declared memory max is rejected at parse.
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    let mem = wb::sec(5, wb::vec(vec![wb::limits(1, Some(1))]));
    let mut seg = vec![0x00, 0x41];
    seg.extend(wb::sleb(65536));
    seg.push(0x0B);
    seg.push(0x02);
    seg.extend(b"XY");
    let bytes = wb::module(&[types, mem, wb::sec(11, wb::vec(vec![seg]))]);
    assert!(Module::parse(&bytes).is_err());
}

// ---------------------------------------------------------------------------
// Parser rejection tests
// ---------------------------------------------------------------------------

fn minimal_module() -> Vec<u8> {
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let code = wb::sec(10, wb::vec(vec![wb::body(&[], &[])]));
    wb::module(&[types, funcs, code])
}

fn single_func_module(body: &[u8], extra_sections: &[Vec<u8>]) -> Vec<u8> {
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let code = wb::sec(10, wb::vec(vec![wb::body(&[], body)]));
    let mut sections: Vec<Vec<u8>> = vec![types, funcs];
    sections.extend_from_slice(extra_sections);
    sections.push(code);
    wb::module(&sections)
}

fn import_func_module(import: Vec<u8>) -> Vec<u8> {
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    wb::module(&[types, wb::sec(2, wb::vec(vec![import]))])
}

#[test]
fn parser_accepts_minimal_and_empty_modules() {
    assert!(Module::parse(&wb::module(&[])).is_ok());
    let m = Module::parse(&minimal_module()).expect("minimal parses");
    assert!(m.imports().is_empty());
    assert!(m.exports().is_empty());
    assert_eq!(m.memory_limits(), (0, None));
    assert_eq!(m.initial_pages(), 0);
    let mut h = NoHost;
    let inst = Instance::instantiate(m, &mut h).expect("minimal instantiates");
    assert!(inst.memory().is_empty());
}

#[test]
fn parser_rejects_malformed_header_and_sections() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("short header", b"\0as".to_vec()),
        ("bad magic", b"\0asx\x01\0\0\0".to_vec()),
        ("bad version", b"\0asm\x02\0\0\0".to_vec()),
        ("version 0", b"\0asm\0\0\0\0".to_vec()),
        ("unknown section id", {
            let mut v = b"\0asm\x01\0\0\0".to_vec();
            v.extend([0x0D, 0x00]);
            v
        }),
        ("section size truncation", {
            let mut v = b"\0asm\x01\0\0\0".to_vec();
            v.extend([0x01, 0x05, 0x00]);
            v
        }),
        ("section size LEB malformed", {
            let mut v = b"\0asm\x01\0\0\0".to_vec();
            v.extend([0x01, 0x80, 0x80, 0x80, 0x80, 0x80]);
            v
        }),
        ("section size LEB too large", {
            let mut v = b"\0asm\x01\0\0\0".to_vec();
            v.extend([0x01, 0x80, 0x80, 0x80, 0x80, 0x70]);
            v
        }),
        ("trailing garbage byte", {
            let mut v = minimal_module();
            v.push(0x55);
            v
        }),
    ];
    for (name, bytes) in &cases {
        assert!(
            Module::parse(bytes).is_err(),
            "case `{}` should be rejected",
            name
        );
    }

    // Duplicate and out-of-order sections.
    let t = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    let f = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let c = wb::sec(10, wb::vec(vec![wb::body(&[], &[])]));
    assert!(Module::parse(&wb::module(&[t.clone(), t.clone()])).is_err());
    assert!(Module::parse(&wb::module(&[f.clone(), t.clone()])).is_err());
    let msec = wb::sec(5, wb::vec(vec![wb::limits(1, None)]));
    let gsec = wb::sec(6, wb::vec(vec![vec![I32, 0x00, 0x41, 0x00, 0x0B]]));
    assert!(Module::parse(&wb::module(&[t.clone(), msec.clone(), gsec.clone()])).is_ok());
    assert!(Module::parse(&wb::module(&[
        t.clone(),
        gsec.clone(),
        msec.clone(),
        c.clone()
    ]))
    .is_err());
    // Custom sections are allowed anywhere, including duplicates.
    let custom = wb::sec(0, {
        let mut p = wb::str_name("name");
        p.extend([0x01, 0x02, 0x03]);
        p
    });
    assert!(Module::parse(&wb::module(&[
        custom.clone(),
        t.clone(),
        custom.clone(),
        f.clone(),
        custom,
        c
    ]))
    .is_ok());
}

#[test]
fn parser_rejects_malformed_types_imports_limits() {
    // Type section issues.
    assert!(Module::parse(&wb::module(&[wb::sec(1, wb::vec(vec![vec![0x61, 0, 0]]))])).is_err());
    assert!(Module::parse(&wb::module(&[wb::sec(
        1,
        wb::vec(vec![vec![0x60, 1, 0x7B, 0]])
    )]))
    .is_err());
    assert!(Module::parse(&wb::module(&[wb::sec(1, vec![0x01, 0x60, 0x00])])).is_err()); // truncated
    assert!(Module::parse(&wb::module(&[wb::sec(
        1,
        vec![0xFF, 0xFF, 0xFF, 0xFF, 0x0F]
    )]))
    .is_err()); // huge count, must not allocate
    assert!(Module::parse(&wb::module(&[wb::sec(
        1,
        wb::vec(vec![wb::functype(&[], &[])])
    )
    .into_iter()
    .chain([0x00])
    .collect()]))
    .is_err()); // trailing byte in section

    // Imports: only function imports allowed.
    let bad_import_mem = {
        let mut i = wb::str_name("m");
        i.extend(wb::str_name("mem"));
        i.push(0x02);
        i.extend(wb::limits(1, None));
        i
    };
    let bad_import_table = {
        let mut i = wb::str_name("m");
        i.extend(wb::str_name("tbl"));
        i.push(0x01);
        i.push(0x70);
        i.extend(wb::limits(1, None));
        i
    };
    let bad_import_global = {
        let mut i = wb::str_name("m");
        i.extend(wb::str_name("glob"));
        i.push(0x03);
        i.push(I32);
        i.push(0x00);
        i
    };
    for imp in [bad_import_mem, bad_import_table, bad_import_global] {
        let err = Module::parse(&import_func_module(imp)).unwrap_err();
        assert!(err.message.contains("imported"), "{}", err);
    }
    let bad_import_kind = {
        let mut i = wb::str_name("m");
        i.extend(wb::str_name("x"));
        i.push(0x04);
        i
    };
    assert!(Module::parse(&import_func_module(bad_import_kind)).is_err());
    let unknown_type = {
        let mut i = wb::str_name("m");
        i.extend(wb::str_name("x"));
        i.push(0x00);
        i.extend(wb::uleb(7));
        i
    };
    assert!(Module::parse(&import_func_module(unknown_type)).is_err());
    let bad_utf8_import = vec![0x01, 0x01, 0xFF, 0x01, 0x61, 0x00, 0x00];
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(2, bad_utf8_import)
    ]))
    .is_err());

    // Limits issues.
    let mem = |limits: Vec<u8>| {
        wb::module(&[
            wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
            wb::sec(5, wb::vec(vec![limits])),
        ])
    };
    assert!(Module::parse(&mem(wb::limits(1, None))).is_ok());
    assert!(Module::parse(&mem(vec![0x01, 0x05, 0x02])).is_err()); // min > max
    assert!(Module::parse(&mem(vec![0x02, 0x01])).is_err()); // bad flags
    assert!(Module::parse(&mem(wb::limits(1, Some(0)))).is_err());
    assert!(Module::parse(&mem(wb::limits(70000, None))).is_err());
    assert!(Module::parse(&mem(wb::limits(0, Some(65537)))).is_err());
    assert!(Module::parse(&mem(vec![0x00])).is_err()); // truncated min
                                                       // Multiple memories.
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(5, wb::vec(vec![wb::limits(1, None), wb::limits(1, None)])),
    ]))
    .is_err());
    // Table issues.
    let table_mod = |tables: Vec<Vec<u8>>| {
        wb::module(&[
            wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
            wb::sec(4, wb::vec(tables)),
        ])
    };
    assert!(Module::parse(&table_mod(vec![{
        let mut t = vec![0x70];
        t.extend(wb::limits(1, None));
        t
    }]))
    .is_ok());
    assert!(Module::parse(&table_mod(vec![
        {
            let mut t = vec![0x70];
            t.extend(wb::limits(1, None));
            t
        },
        {
            let mut t = vec![0x70];
            t.extend(wb::limits(1, None));
            t
        }
    ]))
    .is_err());
    assert!(Module::parse(&table_mod(vec![{
        let mut t = vec![0x6F];
        t.extend(wb::limits(1, None));
        t
    }]))
    .is_err()); // externref table
    assert!(Module::parse(&table_mod(vec![{
        let mut t = vec![0x7B];
        t.extend(wb::limits(1, None));
        t
    }]))
    .is_err());
    assert!(Module::parse(&table_mod(vec![vec![0x70, 0x01, 0x05, 0x02]])).is_err());
}

#[test]
fn parser_rejects_malformed_globals_exports_start() {
    let base = |sections: &[Vec<u8>]| {
        let mut all = vec![wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]))];
        all.extend_from_slice(sections);
        wb::module(&all)
    };

    // Global init must be a single const instruction + end.
    let g_nonconst = wb::sec(
        6,
        wb::vec(vec![vec![I32, 0x00, 0x41, 0x01, 0x41, 0x02, 0x6A, 0x0B]]),
    );
    assert!(Module::parse(&base(&[g_nonconst])).is_err());
    let g_no_end = wb::sec(6, wb::vec(vec![vec![I32, 0x00, 0x41, 0x01]]));
    assert!(Module::parse(&base(&[g_no_end])).is_err());
    let g_bad_mut = wb::sec(6, wb::vec(vec![vec![I32, 0x02, 0x41, 0x00, 0x0B]]));
    assert!(Module::parse(&base(&[g_bad_mut])).is_err());
    let g_type_mismatch = wb::sec(6, wb::vec(vec![vec![I32, 0x00, 0x42, 0x00, 0x0B]]));
    assert!(Module::parse(&base(&[g_type_mismatch])).is_err());
    let g_global_get = wb::sec(6, wb::vec(vec![vec![I32, 0x00, 0x23, 0x00, 0x0B]]));
    assert!(Module::parse(&base(&[g_global_get])).is_err());
    let g_simd = wb::sec(6, wb::vec(vec![vec![0x7B, 0x00, 0x41, 0x00, 0x0B]]));
    assert!(Module::parse(&base(&[g_simd])).is_err());
    assert!(Module::parse(&base(&[wb::sec(
        6,
        wb::vec(vec![vec![I32, 0x00, 0x41, 0x00, 0x0B, 0x00]])
    )]))
    .is_err());

    // Exports.
    let exp = |items: Vec<Vec<u8>>| base(&[wb::sec(7, wb::vec(items))]);
    assert!(Module::parse(&exp(vec![wb::export("a", 0, 0)])).is_err()); // no funcs defined
    let with_func = |ex: Vec<Vec<u8>>| {
        wb::module(&[
            wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
            wb::sec(3, wb::vec(vec![wb::uleb(0)])),
            wb::sec(7, wb::vec(ex)),
            wb::sec(10, wb::vec(vec![wb::body(&[], &[])])),
        ])
    };
    assert!(Module::parse(&with_func(vec![wb::export("a", 0, 0)])).is_ok());
    assert!(Module::parse(&with_func(vec![
        wb::export("a", 0, 0),
        wb::export("a", 0, 0)
    ]))
    .is_err()); // duplicate name
    assert!(Module::parse(&with_func(vec![wb::export("a", 0, 1)])).is_err());
    assert!(Module::parse(&with_func(vec![wb::export("a", 2, 0)])).is_err()); // no memory
    assert!(Module::parse(&with_func(vec![wb::export("a", 1, 0)])).is_err()); // no table
    assert!(Module::parse(&with_func(vec![wb::export("a", 3, 0)])).is_err()); // no global
    assert!(Module::parse(&with_func(vec![wb::export("a", 9, 0)])).is_err()); // bad kind
                                                                              // export name is invalid UTF-8: length 1, byte 0xFF, kind 0, idx 0
    let bad_name: Vec<u8> = vec![0x01, 0xFF, 0x00, 0x00];
    assert!(Module::parse(&with_func(vec![bad_name])).is_err());
    // Abbreviated an exported global index that does not exist.
    let with_global = |ex: Vec<Vec<u8>>| {
        wb::module(&[
            wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
            wb::sec(6, wb::vec(vec![vec![I32, 0x00, 0x41, 0x00, 0x0B]])),
            wb::sec(7, wb::vec(ex)),
        ])
    };
    assert!(Module::parse(&with_global(vec![wb::export("g", 3, 0)])).is_ok());
    assert!(Module::parse(&with_global(vec![wb::export("g", 3, 1)])).is_err());

    // Start section: signature must be () -> () and index must exist.
    let start_bad_sig = wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])])),
        wb::sec(3, wb::vec(vec![wb::uleb(0)])),
        wb::sec(8, wb::uleb(0)),
        wb::sec(10, wb::vec(vec![wb::body(&[], &[0x41, 0x00])])),
    ]);
    assert!(Module::parse(&start_bad_sig).is_err());
    let start_unknown = wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(8, wb::uleb(3)),
    ]);
    assert!(Module::parse(&start_unknown).is_err());
    let mut two_starts = minimal_module();
    // duplicate start sections
    let start = wb::sec(8, wb::uleb(0));
    let t = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    let f = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let c = wb::sec(10, wb::vec(vec![wb::body(&[], &[])]));
    assert!(Module::parse(&wb::module(&[t, f, start.clone(), start, c])).is_err());
    two_starts.clear();
}

#[test]
fn parser_rejects_bad_function_bodies() {
    // Function/code count mismatches.
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
    assert!(Module::parse(&wb::module(&[
        types.clone(),
        wb::sec(3, wb::vec(vec![wb::uleb(0)])),
    ]))
    .is_err());
    assert!(Module::parse(&wb::module(&[
        types.clone(),
        wb::sec(10, wb::vec(vec![wb::body(&[], &[0x41, 0x00])])),
    ]))
    .is_err());
    // Unknown type index in function section.
    assert!(Module::parse(&wb::module(&[
        types.clone(),
        wb::sec(3, wb::vec(vec![wb::uleb(5)])),
        wb::sec(10, wb::vec(vec![wb::body(&[], &[0x41, 0x00])])),
    ]))
    .is_err());

    let bad_bodies: Vec<(&str, Vec<u8>, Vec<Vec<u8>>)> = vec![
        ("unknown opcode 0xFF", vec![0x41, 0x00, 0xFF], vec![]),
        ("unknown opcode 0x27", vec![0x41, 0x00, 0x27], vec![]),
        (
            "exception handling try",
            vec![0x06, 0x40, 0x0B, 0x41, 0x00],
            vec![],
        ),
        (
            "exception handling throw",
            vec![0x08, 0x00, 0x41, 0x00],
            vec![],
        ),
        ("tail call", vec![0x41, 0x00, 0x12, 0x00], vec![]),
        ("SIMD 0xFD", vec![0x41, 0x00, 0xFD, 0x00], vec![]),
        ("atomics 0xFE", vec![0x41, 0x00, 0xFE, 0x00], vec![]),
        ("ref.null", vec![0x41, 0x00, 0xD0, 0x70], vec![]),
        (
            "unknown 0xFC subop 12",
            vec![0x41, 0x00, 0xFC, 0x0C],
            vec![],
        ),
        (
            "0xFC 8 without data count",
            vec![0x41, 0x00, 0xFC, 0x08, 0x00, 0x00],
            vec![],
        ),
        ("missing final end", vec![0x41, 0x00], {
            // built manually below, placeholder
            vec![]
        }),
        ("unbalanced block", vec![0x02, 0x7F], vec![]),
        ("else without if", vec![0x41, 0x00, 0x05], vec![]),
        (
            "second else",
            vec![0x02, 0x7F, 0x04, 0x7F, 0x05, 0x05, 0x0B, 0x0B],
            vec![],
        ),
        (
            "invalid block type",
            vec![0x02, 0x01, 0x41, 0x00, 0x0B],
            vec![],
        ),
        (
            "SIMD block type",
            vec![0x02, 0x7B, 0x0B, 0x41, 0x00],
            vec![],
        ),
        ("br depth too large", vec![0x0C, 0x01, 0x41, 0x00], vec![]),
        (
            "br_if depth too large",
            vec![0x41, 0x00, 0x0D, 0x05, 0x41, 0x00],
            vec![],
        ),
        (
            "br_table target too large",
            vec![0x41, 0x00, 0x0E, 0x01, 0x04, 0x00, 0x41, 0x00],
            vec![],
        ),
        (
            "br_table default too large",
            vec![0x41, 0x00, 0x0E, 0x00, 0x04, 0x41, 0x00],
            vec![],
        ),
        ("unknown local index", vec![0x20, 0x01], vec![]),
        ("unknown local.set", vec![0x20, 0x05], vec![]),
        ("unknown global index", vec![0x23, 0x00], vec![]),
        ("global.set immutable", vec![0x41, 0x00, 0x24, 0x00], vec![]),
        ("unknown function call", vec![0x10, 0x07], vec![]),
        (
            "call_indirect no table",
            vec![0x41, 0x00, 0x41, 0x00, 0x11, 0x00, 0x00],
            vec![],
        ),
        (
            "call_indirect unknown type",
            vec![0x41, 0x00, 0x41, 0x00, 0x11, 0x09, 0x00],
            vec![],
        ),
        (
            "memory op without memory",
            vec![0x41, 0x00, 0x28, 0x02, 0x00],
            vec![],
        ),
        ("memory.size without memory", vec![0x3F, 0x00], vec![]),
        (
            "memory.grow bad reserved byte",
            vec![0x41, 0x00, 0x40, 0x01],
            vec![],
        ),
        ("truncated memarg", vec![0x41, 0x00, 0x28], vec![]),
        (
            "malformed i32 LEB too long",
            vec![0x41, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00],
            vec![],
        ),
        (
            "malformed i32 LEB sign bits",
            vec![0x41, 0x80, 0x80, 0x80, 0x80, 0x70, 0x00],
            vec![],
        ),
        (
            "malformed i64 LEB too long",
            vec![
                0x42, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00, 0x00,
            ],
            vec![],
        ),
        (
            "malformed i64 LEB sign bits",
            vec![
                0x42, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x7E, 0x00,
            ],
            vec![],
        ),
        ("unreachable then bad opcode", vec![0x00, 0xEE], vec![]),
    ];
    for (name, body, extra) in &bad_bodies {
        if *name == "missing final end" {
            continue;
        }
        // Build module where function has result i32; body must be valid prefix ending in end.
        let bytes = single_func_module(body, extra);
        assert!(
            Module::parse(&bytes).is_err(),
            "case `{}` should be rejected",
            name
        );
    }

    // Explicitly malformed body encodings (not via wb::body which appends end).
    let truncated_body = |body_bytes: Vec<u8>| {
        let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
        let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
        let code = wb::sec(
            10,
            wb::vec(vec![{
                let mut b = vec![0x00]; // no locals
                b.extend(body_bytes);
                let mut o = wb::uleb(b.len() as u64);
                o.extend(b);
                o
            }]),
        );
        wb::module(&[types, funcs, code])
    };
    // Body with no final end.
    assert!(Module::parse(&truncated_body(vec![0x41, 0x00])).is_err());
    // Trailing bytes after the final end.
    assert!(Module::parse(&truncated_body(vec![0x41, 0x00, 0x0B, 0x01])).is_err());
    // Empty code entry (no locals count at all).
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let code_empty = wb::sec(10, vec![0x01, 0x00]);
    assert!(Module::parse(&wb::module(&[types, funcs, code_empty])).is_err());
    // Body size larger than code section.
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let code_short = wb::sec(10, vec![0x01, 0x7F, 0x00, 0x41, 0x00, 0x0B]);
    assert!(Module::parse(&wb::module(&[types, funcs, code_short])).is_err());
    // Too many locals.
    let huge_local = wb::body(&[(100_001, I32)], &[0x41, 0x00]);
    assert!(Module::parse(&single_func_module(&[0x41, 0x00], &[])).is_ok());
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[I32])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let code = wb::sec(10, wb::vec(vec![huge_local]));
    assert!(Module::parse(&wb::module(&[types, funcs, code])).is_err());
}

#[test]
fn parser_rejects_global_set_immutable_and_bad_indices() {
    // Immutable global (g0) + function that does global.set 0.
    let bytes = wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(3, wb::vec(vec![wb::uleb(0)])),
        wb::sec(6, wb::vec(vec![vec![I32, 0x00, 0x41, 0x00, 0x0B]])),
        wb::sec(10, wb::vec(vec![wb::body(&[], &[0x41, 0x00, 0x24, 0x00])])),
    ]);
    let err = Module::parse(&bytes).unwrap_err();
    assert!(err.message.contains("immutable"), "{}", err);

    // Mutable global + global.set is fine.
    let bytes = wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(3, wb::vec(vec![wb::uleb(0)])),
        wb::sec(6, wb::vec(vec![vec![I32, 0x01, 0x41, 0x00, 0x0B]])),
        wb::sec(10, wb::vec(vec![wb::body(&[], &[0x41, 0x00, 0x24, 0x00])])),
    ]);
    assert!(Module::parse(&bytes).is_ok());

    // memory.init / data.drop data index validation with datacount.
    let mk = |dc: u32, op: Vec<u8>, data_segs: Vec<Vec<u8>>| {
        wb::module(&[
            wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
            wb::sec(3, wb::vec(vec![wb::uleb(0)])),
            wb::sec(5, wb::vec(vec![wb::limits(1, None)])),
            wb::sec(12, wb::uleb(dc as u64)),
            wb::sec(10, wb::vec(vec![wb::body(&[], &op)])),
            wb::sec(11, wb::vec(data_segs)),
        ])
    };
    let passive = |b: &[u8]| {
        let mut s = vec![0x01];
        s.extend(wb::uleb(b.len() as u64));
        s.extend(b);
        s
    };
    assert!(Module::parse(&mk(
        1,
        vec![0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0xFC, 0x08, 0x00, 0x00],
        vec![passive(b"x")]
    ))
    .is_ok());
    assert!(Module::parse(&mk(
        1,
        vec![0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0xFC, 0x08, 0x01, 0x00],
        vec![passive(b"x")]
    ))
    .is_err()); // data index out of range
    assert!(Module::parse(&mk(1, vec![0xFC, 0x09, 0x01], vec![passive(b"x")])).is_err());
    assert!(Module::parse(&mk(
        2,
        vec![0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0xFC, 0x08, 0x00, 0x00],
        vec![passive(b"x")]
    ))
    .is_err()); // datacount mismatch with data section
    assert!(Module::parse(&mk(
        0,
        vec![0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0xFC, 0x0A, 0x00, 0x00],
        vec![]
    ))
    .is_ok());
    assert!(Module::parse(&mk(
        0,
        vec![0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0xFC, 0x0A, 0x01, 0x00],
        vec![]
    ))
    .is_err()); // memidx != 0
    assert!(Module::parse(&mk(
        0,
        vec![0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0xFC, 0x0B, 0x01],
        vec![]
    ))
    .is_err()); // memidx != 0 in fill
}

#[test]
fn parser_rejects_bad_elements_and_data_sections() {
    // Element sections.
    let types = wb::sec(1, wb::vec(vec![wb::functype(&[], &[])]));
    let funcs = wb::sec(3, wb::vec(vec![wb::uleb(0)]));
    let code = wb::sec(10, wb::vec(vec![wb::body(&[], &[])]));
    let table = wb::sec(
        4,
        wb::vec(vec![{
            let mut t = vec![0x70];
            t.extend(wb::limits(4, None));
            t
        }]),
    );
    let elem_unknown_func = vec![0x00, 0x41, 0x00, 0x0B, 0x01, 0x09];
    assert!(Module::parse(&wb::module(&[
        types.clone(),
        funcs.clone(),
        table.clone(),
        wb::sec(9, wb::vec(vec![elem_unknown_func])),
        code.clone(),
    ]))
    .is_err());
    // Element segment without a table.
    let elem_ok = vec![0x00, 0x41, 0x00, 0x0B, 0x01, 0x00];
    assert!(Module::parse(&wb::module(&[
        types.clone(),
        funcs.clone(),
        wb::sec(9, wb::vec(vec![elem_ok.clone()])),
        code.clone(),
    ]))
    .is_err());
    // Passive/declarative element segments rejected.
    for flags in [1u8, 3, 4, 5, 6, 7, 8] {
        let e = vec![flags, 0x00, 0x00];
        assert!(Module::parse(&wb::module(&[
            types.clone(),
            funcs.clone(),
            table.clone(),
            wb::sec(9, wb::vec(vec![e])),
            code.clone(),
        ]))
        .is_err());
    }
    // Truncated element offset expression.
    let elem_trunc = vec![0x00, 0x41, 0x00];
    assert!(Module::parse(&wb::module(&[
        types.clone(),
        funcs.clone(),
        table.clone(),
        wb::sec(9, wb::vec(vec![elem_trunc])),
        code.clone(),
    ]))
    .is_err());

    // Data sections.
    let data_mod = |segs: Vec<Vec<u8>>, extra: Vec<Vec<u8>>| {
        let mut secs = vec![
            wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
            wb::sec(5, wb::vec(vec![wb::limits(1, None)])),
        ];
        secs.extend(extra);
        secs.push(wb::sec(11, wb::vec(segs)));
        wb::module(&secs)
    };
    let active = |off: i64, b: &[u8]| {
        let mut s = vec![0x00, 0x41];
        s.extend(wb::sleb(off));
        s.push(0x0B);
        s.extend(wb::uleb(b.len() as u64));
        s.extend(b);
        s
    };
    assert!(Module::parse(&data_mod(vec![active(0, b"abc")], vec![])).is_ok());
    // Invalid flags.
    assert!(Module::parse(&data_mod(vec![vec![0x03, 0x00]], vec![])).is_err());
    // Bytes extend past section.
    let truncated = vec![0x00, 0x41, 0x00, 0x0B, 0x10, 0x41];
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(5, wb::vec(vec![wb::limits(1, None)])),
        wb::sec(11, wb::vec(vec![truncated])),
    ]))
    .is_err());
    // Active segment without memory section.
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(11, wb::vec(vec![active(0, b"x")])),
    ]))
    .is_err());
    // Memory index != 0 in flags-2 encoding.
    let mut explicit = vec![0x02];
    explicit.extend(wb::uleb(1));
    explicit.push(0x41);
    explicit.extend(wb::sleb(0));
    explicit.push(0x0B);
    explicit.push(0x01);
    explicit.push(b'x');
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(5, wb::vec(vec![wb::limits(1, None)])),
        wb::sec(11, wb::vec(vec![explicit])),
    ]))
    .is_err());
    // Active data segment with a negative i32 offset: wraps to a huge u32, which
    // is structurally valid but can never fit in memory; instantiate traps.
    let neg = active(-1, b"x");
    let m = Module::parse(&data_mod(vec![neg], vec![])).expect("structurally valid");
    assert_eq!(m.initial_pages(), 65536);
    let err = Instance::instantiate(m, &mut NoHost).err().unwrap();
    assert!(
        err.message.contains("engine limit") || err.message.contains("memory"),
        "{}",
        err
    );
    // Active data growing memory beyond min (but within max) bumps initial_pages.
    let m = Module::parse(&data_mod(
        vec![active(65536, b"x")],
        vec![wb::sec(5, wb::vec(vec![wb::limits(1, Some(3))]))],
    ));
    // (two memory sections is rejected, so check the intended data-past-min case separately)
    assert!(m.is_err());
    let m = Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(5, wb::vec(vec![wb::limits(1, Some(3))])),
        wb::sec(11, wb::vec(vec![active(65536, b"x")])),
    ]))
    .expect("data past min within max is accepted");
    assert_eq!(m.memory_limits(), (1, Some(3)));
    assert_eq!(m.initial_pages(), 2);

    // datacount with no data section and nonzero count.
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(12, wb::uleb(1)),
    ]))
    .is_err());
    // Data count trailing bytes.
    assert!(Module::parse(&wb::module(&[
        wb::sec(1, wb::vec(vec![wb::functype(&[], &[])])),
        wb::sec(12, vec![0x00, 0x00]),
    ]))
    .is_err());
}

// ---------------------------------------------------------------------------
// Parser fuzz: arbitrary / mutated input must never panic
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[test]
fn parser_fuzz_never_panics() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut accepted = 0usize;
    let total = 60_000usize;

    for i in 0..total {
        let buf: Vec<u8> = if i < 20_000 {
            // Pure random / semi-structured garbage.
            let len = rng.below(160);
            let mut b = Vec::with_capacity(len + 8);
            if i % 3 == 0 {
                b.extend_from_slice(b"\0asm\x01\0\0\0");
            } else if i % 3 == 1 {
                // random section id + length prefix bias
                b.push(rng.below(14) as u8);
                b.extend(wb::uleb(rng.below(40) as u64));
            }
            for _ in 0..len {
                b.push((rng.next() & 0xFF) as u8);
            }
            b
        } else {
            // Mutate a real fixture: truncate, flip/insert/delete bytes.
            let src = ALL_FIXTURES[rng.below(ALL_FIXTURES.len())];
            let mut b = src.to_vec();
            let mutations = 1 + rng.below(4);
            for _ in 0..mutations {
                match rng.below(5) {
                    0 if !b.is_empty() => {
                        let cut = rng.below(b.len());
                        b.truncate(cut);
                    }
                    1 if !b.is_empty() => {
                        let p = rng.below(b.len());
                        b[p] ^= 1 << rng.below(8);
                    }
                    2 if !b.is_empty() => {
                        let p = rng.below(b.len());
                        b[p] = (rng.next() & 0xFF) as u8;
                    }
                    3 => {
                        let p = rng.below(b.len() + 1);
                        b.insert(p, (rng.next() & 0xFF) as u8);
                    }
                    _ if !b.is_empty() => {
                        let p = rng.below(b.len());
                        b.remove(p);
                    }
                    _ => {}
                }
            }
            // Occasionally truncate to a random prefix of a fixture.
            if i % 11 == 0 && !b.is_empty() {
                b.truncate(rng.below(b.len()));
            }
            b
        };
        if Module::parse(&buf).is_ok() {
            accepted += 1;
        }
    }
    // Sanity: the fuzzer explored non-trivial paths and mostly produced rejects.
    assert!(accepted > 0, "fuzzer never produced a valid module");
    assert!(accepted < total / 2, "fuzzer accepted too much garbage");
}

/// Byte offsets at which a complete section ends (plus 8 for header-only).
fn section_boundaries(bytes: &[u8]) -> Vec<usize> {
    let mut bounds = vec![8usize];
    let mut i = 8usize;
    while i < bytes.len() {
        i += 1; // id
        let mut size = 0usize;
        let mut shift = 0u32;
        loop {
            let b = bytes[i];
            i += 1;
            size |= ((b & 0x7F) as usize) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                break;
            }
        }
        i += size;
        bounds.push(i);
    }
    bounds
}

#[test]
fn parser_fuzz_all_truncated_fixture_prefixes() {
    // Prefixes that cut inside a section must be rejected; prefixes ending on a
    // section boundary are complete modules and must parse.
    for fixture in ALL_FIXTURES {
        let bounds = section_boundaries(fixture);
        for len in 0..fixture.len() {
            let parsed = Module::parse(&fixture[..len]);
            // A prefix ending inside a section body must always be rejected. A
            // prefix ending on a section boundary may be rejected for semantic
            // reasons (e.g. function section without its code section).
            if !bounds.contains(&len) {
                assert!(
                    parsed.is_err(),
                    "mid-section prefix of len {} unexpectedly parsed",
                    len
                );
            }
        }
        assert!(Module::parse(fixture).is_ok());
    }
}
