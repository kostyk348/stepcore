//! Non-recursive interpreter loop with resumable state (operand stack, call
//! frames, branch labels) stored as plain data.

use crate::decode::{Instr, NULL_FUNC};
use crate::{Host, HostAction, Module, Trap, Val, ValType};

pub(crate) const MAX_FRAMES: usize = 4096;

#[derive(Clone, Copy)]
pub(crate) struct Label {
    pub target: usize,
    pub height: usize,
    pub arity: usize,
    pub is_loop: bool,
}

/// A call frame. Allocation-free: locals live on the operand stack at
/// `[locals_base, locals_base + nlocals)`, branch labels live in the shared
/// `ExecState::labels` vector and result types are looked up in the module
/// by `func` (no per-frame Vec).
pub(crate) struct Frame {
    pub func: u32,
    pub pc: usize,
    /// Stack index of local 0 (the arguments were already there).
    pub locals_base: usize,
    /// params + declared locals.
    pub nlocals: usize,
    /// Operand stack base of this frame (`locals_base + nlocals`).
    pub base: usize,
    /// First label index owned by this frame in `ExecState::labels`.
    pub label_base: usize,
}

pub(crate) struct Pending {
    /// Function index of the suspended import (for its result types).
    pub func: u32,
}

pub(crate) struct ExecState {
    pub memory: Vec<u8>,
    pub pages: u32,
    pub globals: Vec<Val>,
    pub table: Vec<u32>,
    pub data_dropped: Vec<bool>,
    pub stack: Vec<Val>,
    pub frames: Vec<Frame>,
    pub labels: Vec<Label>,
    pub pending: Option<Pending>,
    pub yielded: bool,
    /// Results left on the stack top by the last top-level return.
    pub ret_len: usize,
}

impl ExecState {
    pub fn reset_exec(&mut self) {
        self.stack.clear();
        self.frames.clear();
        self.labels.clear();
        self.pending = None;
        self.yielded = false;
        self.ret_len = 0;
    }

    pub fn base(&self) -> usize {
        self.frames.last().map(|f| f.base).unwrap_or(0)
    }
}

pub(crate) enum RunOutcome {
    /// The outermost frame returned; results are on `stack[..ret_len]`.
    Returned,
    Suspended,
    Yielded,
}

/// Borrowed function signature: `(params, results)` from the module.
pub(crate) fn func_sig(module: &Module, func_idx: u32) -> Result<(&[ValType], &[ValType]), Trap> {
    let nimp = module.imports.len();
    if (func_idx as usize) < nimp {
        let imp = &module.imports[func_idx as usize];
        Ok((&imp.params, &imp.results))
    } else {
        let def = func_idx as usize - nimp;
        let ti = *module
            .func_type_indices
            .get(def)
            .ok_or_else(|| Trap::new("unknown function index"))?;
        let ft = module
            .types
            .get(ti as usize)
            .ok_or_else(|| Trap::new("unknown type index"))?;
        Ok((&ft.params, &ft.results))
    }
}

fn zero_val(t: ValType) -> Val {
    match t {
        ValType::I32 => Val::I32(0),
        ValType::I64 => Val::I64(0),
        ValType::F32 => Val::F32(0.0),
        ValType::F64 => Val::F64(0.0),
    }
}

fn type_name(t: ValType) -> &'static str {
    match t {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
    }
}

fn pop_val(st: &mut ExecState) -> Result<Val, Trap> {
    if st.stack.len() <= st.base() {
        return Err(Trap::new("operand stack underflow"));
    }
    Ok(st.stack.pop().unwrap())
}

fn pop_i32(st: &mut ExecState) -> Result<i32, Trap> {
    match pop_val(st)? {
        Val::I32(v) => Ok(v),
        v => Err(Trap::new(format!(
            "type mismatch: expected i32, got {}",
            type_name(v.ty())
        ))),
    }
}

fn pop_i64(st: &mut ExecState) -> Result<i64, Trap> {
    match pop_val(st)? {
        Val::I64(v) => Ok(v),
        v => Err(Trap::new(format!(
            "type mismatch: expected i64, got {}",
            type_name(v.ty())
        ))),
    }
}

fn pop_f32(st: &mut ExecState) -> Result<f32, Trap> {
    match pop_val(st)? {
        Val::F32(v) => Ok(v),
        v => Err(Trap::new(format!(
            "type mismatch: expected f32, got {}",
            type_name(v.ty())
        ))),
    }
}

fn pop_f64(st: &mut ExecState) -> Result<f64, Trap> {
    match pop_val(st)? {
        Val::F64(v) => Ok(v),
        v => Err(Trap::new(format!(
            "type mismatch: expected f64, got {}",
            type_name(v.ty())
        ))),
    }
}

fn push(st: &mut ExecState, v: Val) {
    st.stack.push(v);
}

fn push_i32(st: &mut ExecState, v: i32) {
    st.stack.push(Val::I32(v));
}

fn push_i64(st: &mut ExecState, v: i64) {
    st.stack.push(Val::I64(v));
}

fn push_f32(st: &mut ExecState, v: f32) {
    st.stack.push(Val::F32(v));
}

fn push_f64(st: &mut ExecState, v: f64) {
    st.stack.push(Val::F64(v));
}

fn check_vals(vals: &[Val], types: &[ValType], what: &str) -> Result<(), Trap> {
    if vals.len() != types.len() {
        return Err(Trap::new(format!(
            "result arity mismatch: expected {} values, got {}",
            types.len(),
            vals.len()
        )));
    }
    for (i, (v, t)) in vals.iter().zip(types.iter()).enumerate() {
        if v.ty() != *t {
            return Err(Trap::new(format!(
                "{} type mismatch at result {}: expected {}, got {}",
                what,
                i,
                type_name(*t),
                type_name(v.ty())
            )));
        }
    }
    Ok(())
}

fn memory_base(addr: i32, offset: u32, width: usize, mem_len: usize) -> Result<usize, Trap> {
    let ea = (addr as u32) as u64 + offset as u64;
    if ea + width as u64 > mem_len as u64 {
        return Err(Trap::new("out of bounds memory access"));
    }
    Ok(ea as usize)
}

fn read_u32_le(mem: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([mem[i], mem[i + 1], mem[i + 2], mem[i + 3]])
}

fn read_u64_le(mem: &[u8], i: usize) -> u64 {
    u64::from_le_bytes([
        mem[i],
        mem[i + 1],
        mem[i + 2],
        mem[i + 3],
        mem[i + 4],
        mem[i + 5],
        mem[i + 6],
        mem[i + 7],
    ])
}

/// Return from the current frame: move the top `arity` values down to
/// `locals_base` (dropping locals and the caller's argument slots in place)
/// and pop the frame. Allocation-free: results are moved with `copy_within`.
fn do_return(module: &Module, st: &mut ExecState) -> Result<(), Trap> {
    let (locals_base, base, func, label_base) = {
        let f = st
            .frames
            .last()
            .ok_or_else(|| Trap::new("return outside function"))?;
        (f.locals_base, f.base, f.func, f.label_base)
    };
    let (_, results) = func_sig(module, func)?;
    let arity = results.len();
    if st.stack.len() < base + arity {
        return Err(Trap::new("operand stack underflow on return"));
    }
    let start = st.stack.len() - arity;
    for (i, (v, t)) in st.stack[start..].iter().zip(results.iter()).enumerate() {
        if v.ty() != *t {
            return Err(Trap::new(format!(
                "return type mismatch at {}: expected {}, got {}",
                i,
                type_name(*t),
                type_name(v.ty())
            )));
        }
    }
    if arity > 0 && start != locals_base {
        st.stack.copy_within(start..start + arity, locals_base);
    }
    st.stack.truncate(locals_base + arity);
    st.labels.truncate(label_base);
    st.frames.pop();
    if st.frames.is_empty() {
        st.ret_len = arity;
    }
    Ok(())
}

/// Perform a branch to `depth` in the current frame. A branch to the implicit
/// function label is a return.
fn do_branch(module: &Module, st: &mut ExecState, depth: u32) -> Result<(), Trap> {
    let label_base = st
        .frames
        .last()
        .ok_or_else(|| Trap::new("branch outside function"))?
        .label_base;
    let n = st.labels.len() - label_base;
    if depth as usize == n {
        return do_return(module, st);
    }
    if depth as usize > n {
        return Err(Trap::new("invalid branch depth"));
    }
    let idx = st.labels.len() - 1 - depth as usize;
    let label = st.labels[idx];
    if st.stack.len() < label.height + label.arity {
        return Err(Trap::new("operand stack underflow on branch"));
    }
    let start = st.stack.len() - label.arity;
    if label.arity > 0 && start != label.height {
        st.stack
            .copy_within(start..start + label.arity, label.height);
    }
    st.stack.truncate(label.height + label.arity);
    st.labels
        .truncate(if label.is_loop { idx + 1 } else { idx });
    st.frames.last_mut().unwrap().pc = label.target;
    Ok(())
}

enum CallEffect {
    Continue,
    Suspended,
}

fn do_call(
    module: &Module,
    st: &mut ExecState,
    host: &mut dyn Host,
    func_idx: u32,
) -> Result<CallEffect, Trap> {
    let (params, results) = func_sig(module, func_idx)?;
    let n = params.len();
    let base = st.base();
    if st.stack.len() < base + n {
        return Err(Trap::new("operand stack underflow in call"));
    }
    let start = st.stack.len() - n;
    check_vals(&st.stack[start..], params, "call argument")?;

    if (func_idx as usize) < module.imports.len() {
        let imp = &module.imports[func_idx as usize];
        let action = {
            let ExecState { stack, memory, .. } = st;
            host.call(&imp.module, &imp.name, &stack[start..], memory)?
        };
        st.stack.truncate(start);
        match action {
            HostAction::Return(vals) => {
                check_vals(&vals, results, "import return")?;
                st.stack.extend(vals);
                Ok(CallEffect::Continue)
            }
            HostAction::Suspend => {
                st.pending = Some(Pending { func: func_idx });
                Ok(CallEffect::Suspended)
            }
        }
    } else {
        let def = func_idx as usize - module.imports.len();
        let body = &module.bodies[def];
        if st.frames.len() >= MAX_FRAMES {
            return Err(Trap::new("call stack exhausted"));
        }
        // Arguments stay on the operand stack as locals[0..n]; declared locals
        // are zero-initialised in place above them.
        for t in &body.locals {
            st.stack.push(zero_val(*t));
        }
        let locals_base = start;
        let nlocals = n + body.locals.len();
        let new_base = locals_base + nlocals;
        let label_base = st.labels.len();
        st.frames.push(Frame {
            func: func_idx,
            pc: 0,
            locals_base,
            nlocals,
            base: new_base,
            label_base,
        });
        Ok(CallEffect::Continue)
    }
}

fn load_op(st: &mut ExecState, op: u8, offset: u32) -> Result<(), Trap> {
    let addr = pop_i32(st)?;
    let mem_len = st.memory.len();
    match op {
        0x28 => {
            let ea = memory_base(addr, offset, 4, mem_len)?;
            let v = read_u32_le(&st.memory, ea) as i32;
            push_i32(st, v);
        }
        0x29 => {
            let ea = memory_base(addr, offset, 8, mem_len)?;
            let v = read_u64_le(&st.memory, ea) as i64;
            push_i64(st, v);
        }
        0x2A => {
            let ea = memory_base(addr, offset, 4, mem_len)?;
            let v = f32::from_bits(read_u32_le(&st.memory, ea));
            push_f32(st, v);
        }
        0x2B => {
            let ea = memory_base(addr, offset, 8, mem_len)?;
            let v = f64::from_bits(read_u64_le(&st.memory, ea));
            push_f64(st, v);
        }
        0x2C => {
            let ea = memory_base(addr, offset, 1, mem_len)?;
            let v = st.memory[ea] as i8 as i32;
            push_i32(st, v);
        }
        0x2D => {
            let ea = memory_base(addr, offset, 1, mem_len)?;
            let v = st.memory[ea] as i32;
            push_i32(st, v);
        }
        0x2E => {
            let ea = memory_base(addr, offset, 2, mem_len)?;
            let v = i16::from_le_bytes([st.memory[ea], st.memory[ea + 1]]) as i32;
            push_i32(st, v);
        }
        0x2F => {
            let ea = memory_base(addr, offset, 2, mem_len)?;
            let v = u16::from_le_bytes([st.memory[ea], st.memory[ea + 1]]) as i32;
            push_i32(st, v);
        }
        0x30 => {
            let ea = memory_base(addr, offset, 1, mem_len)?;
            let v = st.memory[ea] as i8 as i64;
            push_i64(st, v);
        }
        0x31 => {
            let ea = memory_base(addr, offset, 1, mem_len)?;
            let v = st.memory[ea] as i64;
            push_i64(st, v);
        }
        0x32 => {
            let ea = memory_base(addr, offset, 2, mem_len)?;
            let v = i16::from_le_bytes([st.memory[ea], st.memory[ea + 1]]) as i64;
            push_i64(st, v);
        }
        0x33 => {
            let ea = memory_base(addr, offset, 2, mem_len)?;
            let v = u16::from_le_bytes([st.memory[ea], st.memory[ea + 1]]) as i64;
            push_i64(st, v);
        }
        0x34 => {
            let ea = memory_base(addr, offset, 4, mem_len)?;
            let v = read_u32_le(&st.memory, ea) as i32 as i64;
            push_i64(st, v);
        }
        0x35 => {
            let ea = memory_base(addr, offset, 4, mem_len)?;
            let v = read_u32_le(&st.memory, ea) as i64;
            push_i64(st, v);
        }
        _ => return Err(Trap::new("unknown load opcode")),
    }
    Ok(())
}

fn store_op(st: &mut ExecState, op: u8, offset: u32) -> Result<(), Trap> {
    let mem_len = st.memory.len();
    match op {
        0x36 => {
            let v = pop_i32(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 4, mem_len)?;
            st.memory[ea..ea + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
        0x37 => {
            let v = pop_i64(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 8, mem_len)?;
            st.memory[ea..ea + 8].copy_from_slice(&(v as u64).to_le_bytes());
        }
        0x38 => {
            let v = pop_f32(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 4, mem_len)?;
            st.memory[ea..ea + 4].copy_from_slice(&v.to_bits().to_le_bytes());
        }
        0x39 => {
            let v = pop_f64(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 8, mem_len)?;
            st.memory[ea..ea + 8].copy_from_slice(&v.to_bits().to_le_bytes());
        }
        0x3A => {
            let v = pop_i32(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 1, mem_len)?;
            st.memory[ea] = v as u8;
        }
        0x3B => {
            let v = pop_i32(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 2, mem_len)?;
            st.memory[ea..ea + 2].copy_from_slice(&(v as u16).to_le_bytes());
        }
        0x3C => {
            let v = pop_i64(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 1, mem_len)?;
            st.memory[ea] = v as u8;
        }
        0x3D => {
            let v = pop_i64(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 2, mem_len)?;
            st.memory[ea..ea + 2].copy_from_slice(&(v as u16).to_le_bytes());
        }
        0x3E => {
            let v = pop_i64(st)?;
            let addr = pop_i32(st)?;
            let ea = memory_base(addr, offset, 4, mem_len)?;
            st.memory[ea..ea + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
        _ => return Err(Trap::new("unknown store opcode")),
    }
    Ok(())
}

fn trunc_f32_i32(v: f32, signed: bool) -> Result<i32, Trap> {
    let t = v.trunc();
    let ok = if signed {
        t >= -2147483648.0f32 && t < 2147483648.0f32
    } else {
        t >= 0.0f32 && t < 4294967296.0f32
    };
    if !ok || v.is_nan() {
        return Err(Trap::new("invalid conversion of float to integer"));
    }
    Ok(if signed { t as i32 } else { (t as u32) as i32 })
}

fn trunc_f64_i32(v: f64, signed: bool) -> Result<i32, Trap> {
    let t = v.trunc();
    let ok = if signed {
        t >= -2147483648.0f64 && t < 2147483648.0f64
    } else {
        t >= 0.0f64 && t < 4294967296.0f64
    };
    if !ok || v.is_nan() {
        return Err(Trap::new("invalid conversion of float to integer"));
    }
    Ok(if signed { t as i32 } else { (t as u32) as i32 })
}

fn trunc_f32_i64(v: f32, signed: bool) -> Result<i64, Trap> {
    let t = v.trunc();
    let ok = if signed {
        t >= -9223372036854775808.0f32 && t < 9223372036854775808.0f32
    } else {
        t >= 0.0f32 && t < 18446744073709551616.0f32
    };
    if !ok || v.is_nan() {
        return Err(Trap::new("invalid conversion of float to integer"));
    }
    Ok(if signed { t as i64 } else { (t as u64) as i64 })
}

fn trunc_f64_i64(v: f64, signed: bool) -> Result<i64, Trap> {
    let t = v.trunc();
    let ok = if signed {
        t >= -9223372036854775808.0f64 && t < 9223372036854775808.0f64
    } else {
        t >= 0.0f64 && t < 18446744073709551616.0f64
    };
    if !ok || v.is_nan() {
        return Err(Trap::new("invalid conversion of float to integer"));
    }
    Ok(if signed { t as i64 } else { (t as u64) as i64 })
}

fn f32_min(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() || b.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else if a < b {
        a
    } else {
        b
    }
}

fn f32_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_positive() || b.is_sign_positive() {
            0.0
        } else {
            -0.0
        }
    } else if a > b {
        a
    } else {
        b
    }
}

fn f64_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() || b.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else if a < b {
        a
    } else {
        b
    }
}

fn f64_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_positive() || b.is_sign_positive() {
            0.0
        } else {
            -0.0
        }
    } else if a > b {
        a
    } else {
        b
    }
}

fn exec_numeric(code: u32, st: &mut ExecState) -> Result<(), Trap> {
    match code {
        // ---- i32 comparisons ----
        0x45 => {
            let a = pop_i32(st)?;
            push_i32(st, if a == 0 { 1 } else { 0 });
        }
        0x46..=0x4F => {
            let b = pop_i32(st)?;
            let a = pop_i32(st)?;
            let r = match code {
                0x46 => a == b,
                0x47 => a != b,
                0x48 => a < b,
                0x49 => (a as u32) < (b as u32),
                0x4A => a > b,
                0x4B => (a as u32) > (b as u32),
                0x4C => a <= b,
                0x4D => (a as u32) <= (b as u32),
                0x4E => a >= b,
                _ => (a as u32) >= (b as u32),
            };
            push_i32(st, if r { 1 } else { 0 });
        }
        // ---- i64 comparisons ----
        0x50 => {
            let a = pop_i64(st)?;
            push_i32(st, if a == 0 { 1 } else { 0 });
        }
        0x51..=0x5A => {
            let b = pop_i64(st)?;
            let a = pop_i64(st)?;
            let r = match code {
                0x51 => a == b,
                0x52 => a != b,
                0x53 => a < b,
                0x54 => (a as u64) < (b as u64),
                0x55 => a > b,
                0x56 => (a as u64) > (b as u64),
                0x57 => a <= b,
                0x58 => (a as u64) <= (b as u64),
                0x59 => a >= b,
                _ => (a as u64) >= (b as u64),
            };
            push_i32(st, if r { 1 } else { 0 });
        }
        // ---- f32 comparisons ----
        0x5B..=0x60 => {
            let b = pop_f32(st)?;
            let a = pop_f32(st)?;
            let r = match code {
                0x5B => a == b,
                0x5C => a != b,
                0x5D => a < b,
                0x5E => a > b,
                0x5F => a <= b,
                _ => a >= b,
            };
            push_i32(st, if r { 1 } else { 0 });
        }
        // ---- f64 comparisons ----
        0x61..=0x66 => {
            let b = pop_f64(st)?;
            let a = pop_f64(st)?;
            let r = match code {
                0x61 => a == b,
                0x62 => a != b,
                0x63 => a < b,
                0x64 => a > b,
                0x65 => a <= b,
                _ => a >= b,
            };
            push_i32(st, if r { 1 } else { 0 });
        }
        // ---- i32 arithmetic ----
        0x67..=0x78 => {
            if code == 0x67 || code == 0x68 || code == 0x69 {
                let a = pop_i32(st)?;
                let v = match code {
                    0x67 => (a as u32).leading_zeros() as i32,
                    0x68 => (a as u32).trailing_zeros() as i32,
                    _ => (a as u32).count_ones() as i32,
                };
                push_i32(st, v);
            } else {
                let b = pop_i32(st)?;
                let a = pop_i32(st)?;
                let v = match code {
                    0x6A => a.wrapping_add(b),
                    0x6B => a.wrapping_sub(b),
                    0x6C => a.wrapping_mul(b),
                    0x6D => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        if a == i32::MIN && b == -1 {
                            return Err(Trap::new("integer overflow"));
                        }
                        a / b
                    }
                    0x6E => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        ((a as u32) / (b as u32)) as i32
                    }
                    0x6F => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        if a == i32::MIN && b == -1 {
                            0
                        } else {
                            a % b
                        }
                    }
                    0x70 => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        ((a as u32) % (b as u32)) as i32
                    }
                    0x71 => a & b,
                    0x72 => a | b,
                    0x73 => a ^ b,
                    0x74 => a.wrapping_shl(b as u32 & 31),
                    0x75 => a.wrapping_shr(b as u32 & 31),
                    0x76 => ((a as u32).wrapping_shr(b as u32 & 31)) as i32,
                    0x77 => (a as u32).rotate_left(b as u32 & 31) as i32,
                    _ => (a as u32).rotate_right(b as u32 & 31) as i32,
                };
                push_i32(st, v);
            }
        }
        // ---- i64 arithmetic ----
        0x79..=0x8A => {
            if code == 0x79 || code == 0x7A || code == 0x7B {
                let a = pop_i64(st)?;
                let v = match code {
                    0x79 => (a as u64).leading_zeros() as i64,
                    0x7A => (a as u64).trailing_zeros() as i64,
                    _ => (a as u64).count_ones() as i64,
                };
                push_i64(st, v);
            } else {
                let b = pop_i64(st)?;
                let a = pop_i64(st)?;
                let v = match code {
                    0x7C => a.wrapping_add(b),
                    0x7D => a.wrapping_sub(b),
                    0x7E => a.wrapping_mul(b),
                    0x7F => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        if a == i64::MIN && b == -1 {
                            return Err(Trap::new("integer overflow"));
                        }
                        a / b
                    }
                    0x80 => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        ((a as u64) / (b as u64)) as i64
                    }
                    0x81 => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        if a == i64::MIN && b == -1 {
                            0
                        } else {
                            a % b
                        }
                    }
                    0x82 => {
                        if b == 0 {
                            return Err(Trap::new("integer divide by zero"));
                        }
                        ((a as u64) % (b as u64)) as i64
                    }
                    0x83 => a & b,
                    0x84 => a | b,
                    0x85 => a ^ b,
                    0x86 => a.wrapping_shl(b as u32 & 63),
                    0x87 => a.wrapping_shr(b as u32 & 63),
                    0x88 => ((a as u64).wrapping_shr(b as u32 & 63)) as i64,
                    0x89 => (a as u64).rotate_left(b as u32 & 63) as i64,
                    _ => (a as u64).rotate_right(b as u32 & 63) as i64,
                };
                push_i64(st, v);
            }
        }
        // ---- f32 ops ----
        0x8B..=0x98 => {
            if (0x8B..=0x91).contains(&code) {
                let a = pop_f32(st)?;
                let v = match code {
                    0x8B => a.abs(),
                    0x8C => -a,
                    0x8D => a.ceil(),
                    0x8E => a.floor(),
                    0x8F => a.trunc(),
                    0x90 => a.round_ties_even(),
                    _ => a.sqrt(),
                };
                push_f32(st, v);
            } else {
                let b = pop_f32(st)?;
                let a = pop_f32(st)?;
                let v = match code {
                    0x92 => a + b,
                    0x93 => a - b,
                    0x94 => a * b,
                    0x95 => a / b,
                    0x96 => f32_min(a, b),
                    0x97 => f32_max(a, b),
                    _ => a.copysign(b),
                };
                push_f32(st, v);
            }
        }
        // ---- f64 ops ----
        0x99..=0xA6 => {
            if (0x99..=0x9F).contains(&code) {
                let a = pop_f64(st)?;
                let v = match code {
                    0x99 => a.abs(),
                    0x9A => -a,
                    0x9B => a.ceil(),
                    0x9C => a.floor(),
                    0x9D => a.trunc(),
                    0x9E => a.round_ties_even(),
                    _ => a.sqrt(),
                };
                push_f64(st, v);
            } else {
                let b = pop_f64(st)?;
                let a = pop_f64(st)?;
                let v = match code {
                    0xA0 => a + b,
                    0xA1 => a - b,
                    0xA2 => a * b,
                    0xA3 => a / b,
                    0xA4 => f64_min(a, b),
                    0xA5 => f64_max(a, b),
                    _ => a.copysign(b),
                };
                push_f64(st, v);
            }
        }
        // ---- conversions ----
        0xA7 => {
            let a = pop_i64(st)?;
            push_i32(st, a as i32);
        }
        0xA8 => {
            let a = pop_f32(st)?;
            push_i32(st, trunc_f32_i32(a, true)?);
        }
        0xA9 => {
            let a = pop_f32(st)?;
            push_i32(st, trunc_f32_i32(a, false)?);
        }
        0xAA => {
            let a = pop_f64(st)?;
            push_i32(st, trunc_f64_i32(a, true)?);
        }
        0xAB => {
            let a = pop_f64(st)?;
            push_i32(st, trunc_f64_i32(a, false)?);
        }
        0xAC => {
            let a = pop_i32(st)?;
            push_i64(st, a as i64);
        }
        0xAD => {
            let a = pop_i32(st)?;
            push_i64(st, (a as u32) as i64);
        }
        0xAE => {
            let a = pop_f32(st)?;
            push_i64(st, trunc_f32_i64(a, true)?);
        }
        0xAF => {
            let a = pop_f32(st)?;
            push_i64(st, trunc_f32_i64(a, false)?);
        }
        0xB0 => {
            let a = pop_f64(st)?;
            push_i64(st, trunc_f64_i64(a, true)?);
        }
        0xB1 => {
            let a = pop_f64(st)?;
            push_i64(st, trunc_f64_i64(a, false)?);
        }
        0xB2 => {
            let a = pop_i32(st)?;
            push_f32(st, a as f32);
        }
        0xB3 => {
            let a = pop_i32(st)?;
            push_f32(st, (a as u32) as f32);
        }
        0xB4 => {
            let a = pop_i64(st)?;
            push_f32(st, a as f32);
        }
        0xB5 => {
            let a = pop_i64(st)?;
            push_f32(st, (a as u64) as f32);
        }
        0xB6 => {
            let a = pop_f64(st)?;
            push_f32(st, a as f32);
        }
        0xB7 => {
            let a = pop_i32(st)?;
            push_f64(st, a as f64);
        }
        0xB8 => {
            let a = pop_i32(st)?;
            push_f64(st, (a as u32) as f64);
        }
        0xB9 => {
            let a = pop_i64(st)?;
            push_f64(st, a as f64);
        }
        0xBA => {
            let a = pop_i64(st)?;
            push_f64(st, (a as u64) as f64);
        }
        0xBB => {
            let a = pop_f32(st)?;
            push_f64(st, a as f64);
        }
        0xBC => {
            let a = pop_f32(st)?;
            push_i32(st, a.to_bits() as i32);
        }
        0xBD => {
            let a = pop_f64(st)?;
            push_i64(st, a.to_bits() as i64);
        }
        0xBE => {
            let a = pop_i32(st)?;
            push_f32(st, f32::from_bits(a as u32));
        }
        0xBF => {
            let a = pop_i64(st)?;
            push_f64(st, f64::from_bits(a as u64));
        }
        // ---- sign extension ----
        0xC0 => {
            let a = pop_i32(st)?;
            push_i32(st, a as i8 as i32);
        }
        0xC1 => {
            let a = pop_i32(st)?;
            push_i32(st, a as i16 as i32);
        }
        0xC2 => {
            let a = pop_i64(st)?;
            push_i64(st, a as i8 as i64);
        }
        0xC3 => {
            let a = pop_i64(st)?;
            push_i64(st, a as i16 as i64);
        }
        0xC4 => {
            let a = pop_i64(st)?;
            push_i64(st, a as i32 as i64);
        }
        // ---- saturating truncations: 0xFC 0..7, encoded as 0x100 + sub ----
        0x100 => {
            let a = pop_f32(st)?;
            push_i32(st, a as i32);
        }
        0x101 => {
            let a = pop_f32(st)?;
            push_i32(st, (a as u32) as i32);
        }
        0x102 => {
            let a = pop_f64(st)?;
            push_i32(st, a as i32);
        }
        0x103 => {
            let a = pop_f64(st)?;
            push_i32(st, (a as u32) as i32);
        }
        0x104 => {
            let a = pop_f32(st)?;
            push_i64(st, a as i64);
        }
        0x105 => {
            let a = pop_f32(st)?;
            push_i64(st, (a as u64) as i64);
        }
        0x106 => {
            let a = pop_f64(st)?;
            push_i64(st, a as i64);
        }
        0x107 => {
            let a = pop_f64(st)?;
            push_i64(st, (a as u64) as i64);
        }
        _ => return Err(Trap::new(format!("unknown numeric opcode 0x{:X}", code))),
    }
    Ok(())
}

pub(crate) fn run(
    module: &Module,
    st: &mut ExecState,
    host: &mut dyn Host,
    max_ops: Option<u64>,
) -> Result<RunOutcome, Trap> {
    let mut ops: u64 = 0;
    loop {
        if let Some(max) = max_ops {
            if ops >= max {
                st.yielded = true;
                return Ok(RunOutcome::Yielded);
            }
        }
        if st.frames.is_empty() {
            return Ok(RunOutcome::Returned);
        }
        let (func_idx, pc) = {
            let f = st.frames.last().unwrap();
            (f.func, f.pc)
        };
        let def = func_idx as usize - module.imports.len();
        let body = module
            .bodies
            .get(def)
            .ok_or_else(|| Trap::new("invalid function index in frame"))?;
        let instr = body
            .instrs
            .get(pc)
            .ok_or_else(|| Trap::new("program counter out of range"))?;
        st.frames.last_mut().unwrap().pc = pc + 1;
        ops += 1;

        match instr {
            Instr::Unreachable => return Err(Trap::new("unreachable executed")),
            Instr::Nop => {}
            Instr::Block { arity, end } => {
                let height = st.stack.len();
                st.labels.push(Label {
                    target: *end as usize,
                    height,
                    arity: *arity as usize,
                    is_loop: false,
                });
            }
            Instr::Loop { start } => {
                let height = st.stack.len();
                st.labels.push(Label {
                    target: *start as usize,
                    height,
                    arity: 0,
                    is_loop: true,
                });
            }
            Instr::If {
                arity,
                else_pc,
                end,
            } => {
                let cond = pop_i32(st)?;
                let height = st.stack.len();
                st.labels.push(Label {
                    target: *end as usize,
                    height,
                    arity: *arity as usize,
                    is_loop: false,
                });
                if cond == 0 {
                    if *else_pc != u32::MAX {
                        st.frames.last_mut().unwrap().pc = *else_pc as usize;
                    } else {
                        st.labels.pop();
                        st.frames.last_mut().unwrap().pc = *end as usize;
                    }
                }
            }
            Instr::Else { end } => {
                st.labels.pop();
                st.frames.last_mut().unwrap().pc = *end as usize;
            }
            Instr::End => {
                let label_base = st.frames.last().unwrap().label_base;
                if st.labels.len() > label_base {
                    st.labels.pop();
                } else {
                    do_return(module, st)?;
                }
            }
            Instr::Br(d) => {
                do_branch(module, st, *d)?;
            }
            Instr::BrIf(d) => {
                let cond = pop_i32(st)?;
                if cond != 0 {
                    do_branch(module, st, *d)?;
                }
            }
            Instr::BrTable(targets, default) => {
                let idx = pop_i32(st)? as u32 as usize;
                let d = if idx < targets.len() {
                    targets[idx]
                } else {
                    *default
                };
                do_branch(module, st, d)?;
            }
            Instr::Return => {
                do_return(module, st)?;
            }
            Instr::Call(idx) => {
                if let CallEffect::Suspended = do_call(module, st, host, *idx)? {
                    return Ok(RunOutcome::Suspended);
                }
            }
            Instr::CallIndirect(ti) => {
                let idx = pop_i32(st)? as u32;
                let expected = module
                    .types
                    .get(*ti as usize)
                    .ok_or_else(|| Trap::new("unknown type index in call_indirect"))?;
                if idx as usize >= st.table.len() {
                    return Err(Trap::new("undefined element in call_indirect"));
                }
                let f = st.table[idx as usize];
                if f == NULL_FUNC {
                    return Err(Trap::new("uninitialized element in call_indirect"));
                }
                let (actual_params, actual_results) = func_sig(module, f)?;
                if actual_params != expected.params.as_slice()
                    || actual_results != expected.results.as_slice()
                {
                    return Err(Trap::new("indirect call type mismatch"));
                }
                if let CallEffect::Suspended = do_call(module, st, host, f)? {
                    return Ok(RunOutcome::Suspended);
                }
            }
            Instr::Drop => {
                pop_val(st)?;
            }
            Instr::Select => {
                let cond = pop_i32(st)?;
                let b = pop_val(st)?;
                let a = pop_val(st)?;
                if a.ty() != b.ty() {
                    return Err(Trap::new("select operands have different types"));
                }
                push(st, if cond != 0 { a } else { b });
            }
            Instr::LocalGet(l) => {
                let f = st.frames.last().unwrap();
                let l = *l as usize;
                if l >= f.nlocals {
                    return Err(Trap::new("local index out of range"));
                }
                let v = st.stack[f.locals_base + l];
                push(st, v);
            }
            Instr::LocalSet(l) => {
                let v = pop_val(st)?;
                let (lb, nl) = {
                    let f = st.frames.last().unwrap();
                    (f.locals_base, f.nlocals)
                };
                let l = *l as usize;
                if l >= nl {
                    return Err(Trap::new("local index out of range"));
                }
                st.stack[lb + l] = v;
            }
            Instr::LocalTee(l) => {
                if st.stack.len() <= st.base() {
                    return Err(Trap::new("operand stack underflow"));
                }
                let v = *st.stack.last().unwrap();
                let (lb, nl) = {
                    let f = st.frames.last().unwrap();
                    (f.locals_base, f.nlocals)
                };
                let l = *l as usize;
                if l >= nl {
                    return Err(Trap::new("local index out of range"));
                }
                st.stack[lb + l] = v;
            }
            Instr::GlobalGet(g) => {
                let v = st
                    .globals
                    .get(*g as usize)
                    .cloned()
                    .ok_or_else(|| Trap::new("global index out of range"))?;
                push(st, v);
            }
            Instr::GlobalSet(g) => {
                let v = pop_val(st)?;
                let slot = st
                    .globals
                    .get_mut(*g as usize)
                    .ok_or_else(|| Trap::new("global index out of range"))?;
                if slot.ty() != v.ty() {
                    return Err(Trap::new("global.set type mismatch"));
                }
                *slot = v;
            }
            Instr::Load(op, offset) => load_op(st, *op, *offset)?,
            Instr::Store(op, offset) => store_op(st, *op, *offset)?,
            Instr::MemorySize => push_i32(st, st.pages as i32),
            Instr::MemoryGrow => {
                let delta = pop_i32(st)? as u32;
                let current = st.pages;
                let max_pages = module
                    .memory
                    .and_then(|m| m.max)
                    .unwrap_or(crate::decode::MAX_ENGINE_PAGES)
                    .min(65536)
                    .min(crate::decode::MAX_ENGINE_PAGES);
                let new_pages = match current.checked_add(delta) {
                    Some(n) if n <= max_pages => n,
                    _ => {
                        push_i32(st, -1);
                        continue;
                    }
                };
                if delta == 0 {
                    push_i32(st, current as i32);
                    continue;
                }
                let add_bytes = (delta as usize).saturating_mul(65536);
                let new_len = (new_pages as usize).saturating_mul(65536);
                if st.memory.try_reserve_exact(add_bytes).is_err() {
                    push_i32(st, -1);
                    continue;
                }
                st.memory.resize(new_len, 0);
                st.pages = new_pages;
                push_i32(st, current as i32);
            }
            Instr::MemoryInit(di) => {
                let n = pop_i32(st)? as u32 as u64;
                let s = pop_i32(st)? as u32 as u64;
                let d = pop_i32(st)? as u32 as u64;
                let mem_len = st.memory.len() as u64;
                if d + n > mem_len {
                    return Err(Trap::new("out of bounds memory access in memory.init"));
                }
                let di = *di as usize;
                let seg = module
                    .data
                    .get(di)
                    .ok_or_else(|| Trap::new("unknown data segment in memory.init"))?;
                let dropped = st.data_dropped.get(di).copied().unwrap_or(true);
                let seg_len = if dropped {
                    0u64
                } else {
                    seg.bytes.len() as u64
                };
                if s + n > seg_len {
                    return Err(Trap::new("out of bounds data segment in memory.init"));
                }
                let (ds, ss, nn) = (d as usize, s as usize, n as usize);
                if nn > 0 {
                    st.memory[ds..ds + nn].copy_from_slice(&seg.bytes[ss..ss + nn]);
                }
            }
            Instr::DataDrop(di) => {
                let di = *di as usize;
                let slot = st
                    .data_dropped
                    .get_mut(di)
                    .ok_or_else(|| Trap::new("unknown data segment in data.drop"))?;
                *slot = true;
            }
            Instr::MemoryCopy => {
                let n = pop_i32(st)? as u32 as u64;
                let s = pop_i32(st)? as u32 as u64;
                let d = pop_i32(st)? as u32 as u64;
                let mem_len = st.memory.len() as u64;
                if d + n > mem_len || s + n > mem_len {
                    return Err(Trap::new("out of bounds memory access in memory.copy"));
                }
                let (ds, ss, nn) = (d as usize, s as usize, n as usize);
                st.memory.copy_within(ss..ss + nn, ds);
            }
            Instr::MemoryFill => {
                let n = pop_i32(st)? as u32 as u64;
                let val = pop_i32(st)? as u8;
                let d = pop_i32(st)? as u32 as u64;
                let mem_len = st.memory.len() as u64;
                if d + n > mem_len {
                    return Err(Trap::new("out of bounds memory access in memory.fill"));
                }
                let (ds, nn) = (d as usize, n as usize);
                st.memory[ds..ds + nn].fill(val);
            }
            Instr::I32Const(v) => push_i32(st, *v),
            Instr::I64Const(v) => push_i64(st, *v),
            Instr::F32Const(v) => push_f32(st, *v),
            Instr::F64Const(v) => push_f64(st, *v),
            Instr::Numeric(code) => exec_numeric(*code, st)?,
        }
    }
}
