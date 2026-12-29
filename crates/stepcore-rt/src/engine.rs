//! Execution engine abstraction: the continuable interpreter (default) or a
//! native AOT image (ADR 0004 §4). The runtime only talks to this enum.

use stepcore_wasm::{CallOutcome, CallStatus, Host, Instance, Trap, Val};

use crate::native::NativeInstance;

pub enum Engine {
    Interp(Instance),
    Native(NativeInstance),
}

impl Engine {
    pub fn is_native(&self) -> bool {
        matches!(self, Engine::Native(_))
    }

    pub fn memory(&self) -> &[u8] {
        match self {
            Engine::Interp(i) => i.memory(),
            Engine::Native(n) => n.memory(),
        }
    }

    pub fn memory_mut(&mut self) -> &mut [u8] {
        match self {
            Engine::Interp(i) => i.memory_mut(),
            Engine::Native(n) => n.memory_mut(),
        }
    }

    pub fn memory_pages(&self) -> u32 {
        match self {
            Engine::Interp(i) => i.memory_pages(),
            Engine::Native(n) => n.memory_pages(),
        }
    }

    pub fn call_into(
        &mut self,
        name: &str,
        args: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        match self {
            Engine::Interp(i) => i.call_into(name, args, host, max_ops, out),
            Engine::Native(n) => n.call_into(name, args, host, out),
        }
    }

    pub fn call(
        &mut self,
        name: &str,
        args: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
    ) -> Result<CallOutcome, Trap> {
        match self {
            Engine::Interp(i) => i.call(name, args, host, max_ops),
            Engine::Native(n) => {
                let mut out = Vec::with_capacity(4);
                match n.call_into(name, args, host, &mut out)? {
                    CallStatus::Returned => Ok(CallOutcome::Returned(out)),
                    CallStatus::Suspended => Ok(CallOutcome::Suspended),
                    CallStatus::Yielded => Ok(CallOutcome::Yielded),
                }
            }
        }
    }

    pub fn resume(
        &mut self,
        args: &[Val],
        host: &mut dyn Host,
        max_ops: Option<u64>,
    ) -> Result<CallOutcome, Trap> {
        match self {
            Engine::Interp(i) => i.resume(args, host, max_ops),
            Engine::Native(n) => {
                let mut out = Vec::with_capacity(4);
                match n.resume_into(args, host, &mut out)? {
                    CallStatus::Returned => Ok(CallOutcome::Returned(out)),
                    CallStatus::Suspended => Ok(CallOutcome::Suspended),
                    CallStatus::Yielded => Ok(CallOutcome::Yielded),
                }
            }
        }
    }
}
