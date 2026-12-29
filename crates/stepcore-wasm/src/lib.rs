//! Zero-dependency WebAssembly MVP interpreter with suspend/resume.
//!
//! Supported features: WebAssembly MVP core (wasm32) plus sign-extension ops,
//! bulk memory (memory.copy / memory.fill / memory.init / data.drop),
//! non-trapping float-to-int conversions (0xFC 0..7), mutable globals.
//! Rejects SIMD, threads/atomics, multi-memory, exception handling, tail
//! calls, reference types, imported memory/table/global; WASI imports are
//! simply "unknown imports" resolved by the host.
//!
//! Execution is driven by a non-recursive loop: the operand stack, call frames
//! and branch labels live in `ExecState` as plain data, so an import can
//! suspend the instance or an op budget can yield it and later resume with
//! every frame intact.

use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

pub mod aot;
mod decode;
mod exec;

use decode::{FuncBody, FuncType, GlobalDef, MemoryType, TableType};
use exec::{ExecState, Frame, Pending, RunOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValType {
    I32,
    I64,
    F32,
    F64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Val {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

impl Val {
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Val::I32(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Val::I64(v) => Some(*v),
            _ => None,
        }
    }
    pub fn ty(&self) -> ValType {
        match self {
            Val::I32(_) => ValType::I32,
            Val::I64(_) => ValType::I64,
            Val::F32(_) => ValType::F32,
            Val::F64(_) => ValType::F64,
        }
    }
}

/// An imported function as declared by the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportFunc {
    pub module: String,
    pub name: String,
    pub params: Vec<ValType>,
    pub results: Vec<ValType>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExportKind {
    Func(u32),
    Memory,
    Table,
    Global(u32),
}

/// Any decode/validation/execution failure. A trap never panics the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trap {
    pub message: String,
}

impl Trap {
    pub fn new(message: impl Into<String>) -> Trap {
        Trap {
            message: message.into(),
        }
    }
}

impl fmt::Display for Trap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Trap {}

/// A parsed (and validated) module.
#[derive(Debug)]
pub struct Module {
    pub(crate) imports: Vec<ImportFunc>,
    pub(crate) types: Vec<FuncType>,
    /// Type index for every defined function (in index order after imports).
    pub(crate) func_type_indices: Vec<u32>,
    pub(crate) bodies: Vec<Rc<FuncBody>>,
    pub(crate) table: Option<TableType>,
    pub(crate) memory: Option<MemoryType>,
    pub(crate) globals: Vec<GlobalDef>,
    pub(crate) exports: Vec<(String, ExportKind)>,
    pub(crate) start: Option<u32>,
    pub(crate) elems: Vec<decode::ElemSeg>,
    pub(crate) data: Vec<decode::DataSeg>,
    pub(crate) initial_pages: u32,
}

impl Module {
    /// Parse and validate a wasm binary. Must not panic on arbitrary bytes.
    pub fn parse(bytes: &[u8]) -> Result<Module, Trap> {
        decode::parse_module(bytes)
    }

    /// Imported functions in import order (only func imports are supported;
    /// importing a memory/table/global is a validation error).
    pub fn imports(&self) -> &[ImportFunc] {
        &self.imports
    }

    pub fn exports(&self) -> &[(String, ExportKind)] {
        &self.exports
    }

    pub fn export(&self, name: &str) -> Option<&ExportKind> {
        self.exports()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, k)| k)
    }

    /// Linear memory limits in pages (64 KiB each): (min, max).
    pub fn memory_limits(&self) -> (u32, Option<u32>) {
        match &self.memory {
            Some(m) => (m.min, m.max),
            None => (0, None),
        }
    }

    /// Least memory (pages) the module needs, from min limits and data segment ends.
    pub fn initial_pages(&self) -> u32 {
        self.initial_pages
    }

    /// Signature `(params, results)` of a function by index (imports first).
    pub fn func_signature(&self, func_idx: u32) -> Option<(Vec<ValType>, Vec<ValType>)> {
        let n_imp = self.imports.len() as u32;
        if func_idx < n_imp {
            let imp = &self.imports[func_idx as usize];
            Some((imp.params.clone(), imp.results.clone()))
        } else {
            let def = (func_idx - n_imp) as usize;
            let ti = *self.func_type_indices.get(def)?;
            let ty = self.types.get(ti as usize)?;
            Some((ty.params.clone(), ty.results.clone()))
        }
    }

    /// Signature of an exported function.
    pub fn export_signature(&self, name: &str) -> Option<(Vec<ValType>, Vec<ValType>)> {
        match self.export(name)? {
            ExportKind::Func(idx) => self.func_signature(*idx),
            _ => None,
        }
    }
}

/// What a host import handler decides when the module calls it.
pub enum HostAction {
    /// Return these values (must match the import's declared result types).
    Return(Vec<Val>),
    /// Suspend the instance. The call stack is preserved; `Instance::resume`
    /// later supplies the return values.
    Suspend,
}

/// Host callback for imported functions. `memory` is the instance's linear memory
/// so the host can read/write buffers in place (zero-copy).
pub trait Host {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[Val],
        memory: &mut [u8],
    ) -> Result<HostAction, Trap>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallOutcome {
    /// Function returned these values.
    Returned(Vec<Val>),
    /// An import returned `HostAction::Suspend`; call `Instance::resume` later.
    Suspended,
    /// The op budget passed to call/resume ran out; call `Instance::resume(&[], ..)` to continue.
    Yielded,
}

/// Allocation-free call status: results are written into the caller's `out`
/// buffer by `call_into` / `resume_into`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    Returned,
    Suspended,
    Yielded,
}

/// A module instance: linear memory, globals, table, operand/call stacks.
pub struct Instance {
    module: Arc<Module>,
    state: ExecState,
}

fn type_name(t: ValType) -> &'static str {
    match t {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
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

fn check_val_types(vals: &[Val], types: &[ValType], what: &str) -> Result<(), Trap> {
    if vals.len() != types.len() {
        return Err(Trap::new(format!(
            "{}: expected {} value(s), got {}",
            what,
            types.len(),
            vals.len()
        )));
    }
    for (i, (v, t)) in vals.iter().zip(types.iter()).enumerate() {
        if v.ty() != *t {
            return Err(Trap::new(format!(
                "{}: argument {} expected {}, got {}",
                what,
                i,
                type_name(*t),
                type_name(v.ty())
            )));
        }
    }
    Ok(())
}

impl Instance {
    /// Instantiate: allocate memory, init globals/data/table, run the `start`
    /// function if present (host calls from `start` go to `host`).
    pub fn instantiate(module: Module, host: &mut dyn Host) -> Result<Instance, Trap> {
        Self::instantiate_shared(Arc::new(module), host)
    }

    /// Instantiate from a shared module: a fork reuses the parent's parsed
    /// module (`Arc` clone) instead of re-parsing or copying it.
    pub fn instantiate_shared(module: Arc<Module>, host: &mut dyn Host) -> Result<Instance, Trap> {
        let initial_pages = module.initial_pages();
        if let (min, Some(max)) = module.memory_limits() {
            if min > max || initial_pages > max {
                return Err(Trap::new("initial memory size exceeds declared maximum"));
            }
        }
        if initial_pages > decode::MAX_MEMORY_PAGES {
            return Err(Trap::new("initial memory size exceeds 65536 pages"));
        }
        if initial_pages > decode::MAX_ENGINE_PAGES {
            return Err(Trap::new(
                "initial memory size exceeds engine limit (4096 pages)",
            ));
        }
        let byte_len = (initial_pages as usize)
            .checked_mul(65536)
            .ok_or_else(|| Trap::new("memory size overflow"))?;
        let mut memory: Vec<u8> = Vec::new();
        memory
            .try_reserve_exact(byte_len)
            .map_err(|_| Trap::new("out of memory while allocating linear memory"))?;
        memory.resize(byte_len, 0);

        let globals: Vec<Val> = module.globals.iter().map(|g| g.init).collect();

        let table_min = module.table.map(|t| t.min).unwrap_or(0);
        let mut table: Vec<u32> = vec![decode::NULL_FUNC; table_min as usize];
        for seg in &module.elems {
            let off = seg.offset as u64;
            let end = off + seg.funcs.len() as u64;
            if end > table.len() as u64 {
                return Err(Trap::new("element segment out of bounds"));
            }
            let off = off as usize;
            table[off..off + seg.funcs.len()].copy_from_slice(&seg.funcs);
        }

        for seg in &module.data {
            if let Some(off) = seg.offset {
                let end = off as u64 + seg.bytes.len() as u64;
                if end > memory.len() as u64 {
                    return Err(Trap::new("data segment out of bounds"));
                }
                let off = off as usize;
                memory[off..off + seg.bytes.len()].copy_from_slice(&seg.bytes);
            }
        }
        // Active data segments are dropped once instantiated.
        let data_dropped: Vec<bool> = module.data.iter().map(|d| d.offset.is_some()).collect();

        let state = ExecState {
            memory,
            pages: initial_pages,
            globals,
            table,
            data_dropped,
            stack: Vec::new(),
            frames: Vec::new(),
            labels: Vec::new(),
            pending: None,
            yielded: false,
            ret_len: 0,
        };
        let mut inst = Instance { module, state };

        if let Some(start) = inst.module.start {
            let mut out = Vec::new();
            match inst.invoke_into(start, &[], host, None, &mut out)? {
                CallStatus::Returned => {}
                CallStatus::Suspended => {
                    inst.state.reset_exec();
                    return Err(Trap::new("start function suspended"));
                }
                CallStatus::Yielded => {
                    inst.state.reset_exec();
                    return Err(Trap::new("start function yielded"));
                }
            }
        }
        Ok(inst)
    }

    pub fn memory(&self) -> &[u8] {
        &self.state.memory
    }

    pub fn memory_mut(&mut self) -> &mut [u8] {
        &mut self.state.memory
    }

    pub fn memory_pages(&self) -> u32 {
        self.state.pages
    }

    pub fn is_suspended(&self) -> bool {
        self.state.pending.is_some()
    }

    /// Call an exported function from a fresh call stack.
    /// `max_ops`: stop with `CallOutcome::Yielded` after roughly this many
    /// instructions (None = run to completion/suspension). While suspended a
    /// new call is an error.
    pub fn call(
        &mut self,
        export: &str,
        args: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
    ) -> Result<CallOutcome, Trap> {
        let mut out = Vec::new();
        let st = self.call_into(export, args, host, max_ops, &mut out)?;
        Ok(match st {
            CallStatus::Returned => CallOutcome::Returned(out),
            CallStatus::Suspended => CallOutcome::Suspended,
            CallStatus::Yielded => CallOutcome::Yielded,
        })
    }

    /// Like `call`, but writes the returned values into `out` (cleared first)
    /// and returns a status without allocating. With a reused `out` buffer and
    /// the interpreter's reusable operand/frame/label stacks, a call performs
    /// no heap allocation once the stacks have warmed up.
    pub fn call_into(
        &mut self,
        export: &str,
        args: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        if self.state.pending.is_some() || self.state.yielded || !self.state.frames.is_empty() {
            return Err(Trap::new(
                "instance has a suspended or yielded call; resume it first",
            ));
        }
        let idx = match self.module.export(export) {
            Some(ExportKind::Func(i)) => *i,
            Some(_) => return Err(Trap::new(format!("export `{}` is not a function", export))),
            None => return Err(Trap::new(format!("unknown export `{}`", export))),
        };
        self.invoke_into(idx, args, host, max_ops, out)
    }

    /// Resume a suspended call (supply the import's results) or a yielded call
    /// (pass `&[]`). Error if not suspended and not yielded.
    pub fn resume(
        &mut self,
        results: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
    ) -> Result<CallOutcome, Trap> {
        let mut out = Vec::new();
        let st = self.resume_into(results, host, max_ops, &mut out)?;
        Ok(match st {
            CallStatus::Returned => CallOutcome::Returned(out),
            CallStatus::Suspended => CallOutcome::Suspended,
            CallStatus::Yielded => CallOutcome::Yielded,
        })
    }

    /// Allocation-free `resume`: results go into `out`.
    pub fn resume_into(
        &mut self,
        results: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        if let Some(pending) = self.state.pending.take() {
            let (_, expected) = exec::func_sig(&self.module, pending.func)?;
            if results.len() != expected.len()
                || results
                    .iter()
                    .zip(expected.iter())
                    .any(|(v, t)| v.ty() != *t)
            {
                self.state.reset_exec();
                return Err(Trap::new(
                    "resume results do not match suspended import signature",
                ));
            }
            if self.state.frames.is_empty() {
                // The suspended call was itself an exported imported function.
                self.state.yielded = false;
                out.clear();
                out.extend_from_slice(results);
                return Ok(CallStatus::Returned);
            }
            self.state.stack.extend_from_slice(results);
            self.state.yielded = false;
            return self.run_loop_into(host, max_ops, out);
        }
        if self.state.yielded {
            if !results.is_empty() {
                return Err(Trap::new("resume of a yielded call takes no results"));
            }
            self.state.yielded = false;
            return self.run_loop_into(host, max_ops, out);
        }
        Err(Trap::new("instance is not suspended or yielded"))
    }

    fn invoke_into(
        &mut self,
        func_idx: u32,
        args: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        let is_import = (func_idx as usize) < self.module.imports.len();
        {
            let (param_types, _) = exec::func_sig(&self.module, func_idx)?;
            check_val_types(args, param_types, "call arguments")?;
        }

        self.state.reset_exec();

        if is_import {
            let imp = &self.module.imports[func_idx as usize];
            let action = host.call(&imp.module, &imp.name, args, &mut self.state.memory)?;
            let (_, result_types) = exec::func_sig(&self.module, func_idx)?;
            return match action {
                HostAction::Return(vals) => {
                    check_val_types(&vals, result_types, "import return values")?;
                    out.clear();
                    out.extend(vals);
                    Ok(CallStatus::Returned)
                }
                HostAction::Suspend => {
                    self.state.pending = Some(Pending { func: func_idx });
                    Ok(CallStatus::Suspended)
                }
            };
        }

        let def = func_idx as usize - self.module.imports.len();
        let body = &self.module.bodies[def];
        // Arguments become locals[0..n] in place; declared locals are pushed zeroed.
        let nlocals = args.len() + body.locals.len();
        self.state.stack.extend_from_slice(args);
        for t in &body.locals {
            self.state.stack.push(zero_val(*t));
        }
        self.state.frames.push(Frame {
            func: func_idx,
            pc: 0,
            locals_base: 0,
            nlocals,
            base: nlocals,
            label_base: 0,
        });
        self.run_loop_into(host, max_ops, out)
    }

    fn run_loop_into(
        &mut self,
        host: &mut dyn Host,
        max_ops: Option<u64>,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        match exec::run(&self.module, &mut self.state, host, max_ops) {
            Ok(RunOutcome::Returned) => {
                let n = self.state.ret_len.min(self.state.stack.len());
                out.clear();
                out.extend_from_slice(&self.state.stack[..n]);
                self.state.reset_exec();
                Ok(CallStatus::Returned)
            }
            Ok(RunOutcome::Suspended) => Ok(CallStatus::Suspended),
            Ok(RunOutcome::Yielded) => Ok(CallStatus::Yielded),
            Err(e) => {
                self.state.reset_exec();
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests;
