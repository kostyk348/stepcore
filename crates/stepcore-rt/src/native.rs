//! Native AOT backend: loads a shared library produced by `stepcore aot --build`
//! (wasm -> C, see `docs/adr/0004-...md` §4) and drives it through the same
//! surface as the interpreter.
//!
//! Step cores run the export wrapper directly (`setjmp`/`longjmp` traps);
//! POSIX modules (ones with imports) run `_start` on a fiber created by the
//! generated library (Win32 fibers / ucontext), so an import that returns
//! `HostAction::Suspend` simply switches back to the host and resumes with the
//! reply value.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

use stepcore_wasm::{CallStatus, Host, HostAction, Module, Trap, Val, ValType};

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    extern "system" {
        fn LoadLibraryA(name: *const u8) -> *mut c_void;
        fn GetProcAddress(h: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(h: *mut c_void) -> i32;
    }
    pub unsafe fn load(path: &str) -> Result<*mut c_void, String> {
        let mut bytes = path.as_bytes().to_vec();
        bytes.push(0);
        let h = LoadLibraryA(bytes.as_ptr());
        if h.is_null() {
            Err(format!("cannot load native library '{}'", path))
        } else {
            Ok(h)
        }
    }
    pub unsafe fn sym(h: *mut c_void, name: &str) -> Option<*mut c_void> {
        let mut bytes = name.as_bytes().to_vec();
        bytes.push(0);
        let p = GetProcAddress(h, bytes.as_ptr());
        if p.is_null() {
            None
        } else {
            Some(p)
        }
    }
    pub unsafe fn unload(h: *mut c_void) {
        FreeLibrary(h);
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::{c_void, CStr, CString};
    extern "C" {
        fn dlopen(name: *const i8, flags: i32) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const i8) -> *mut c_void;
        fn dlclose(h: *mut c_void) -> i32;
        fn dlerror() -> *const i8;
    }
    pub unsafe fn load(path: &str) -> Result<*mut c_void, String> {
        let c = CString::new(path).map_err(|_| "bad library path".to_string())?;
        let h = dlopen(c.as_ptr(), 2 /* RTLD_NOW */);
        if h.is_null() {
            let e = dlerror();
            Err(if e.is_null() {
                "dlopen failed".to_string()
            } else {
                CStr::from_ptr(e).to_string_lossy().into_owned()
            })
        } else {
            Ok(h)
        }
    }
    pub unsafe fn sym(h: *mut c_void, name: &str) -> Option<*mut c_void> {
        let c = CString::new(name).ok()?;
        let p = dlsym(h, c.as_ptr());
        if p.is_null() {
            None
        } else {
            Some(p)
        }
    }
    pub unsafe fn unload(h: *mut c_void) {
        dlclose(h);
    }
}

type ScCreate = unsafe extern "C" fn() -> *mut c_void;
type ScDestroy = unsafe extern "C" fn(*mut c_void);
type ScMemPtr = unsafe extern "C" fn(*mut c_void) -> *mut u8;
type ScMemLen = unsafe extern "C" fn(*mut c_void) -> u32;
type ScMemPages = unsafe extern "C" fn(*mut c_void) -> u32;
type ScTrapMsg = unsafe extern "C" fn(*mut c_void) -> *const i8;
type ScExp = unsafe extern "C" fn(*mut c_void, *mut u64) -> i32;
type ScSetImport = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    unsafe extern "C" fn(*mut c_void, u32, *mut u64, *mut i32) -> u64,
);
type ScPrep = unsafe extern "C" fn(*mut c_void);
type ScFiberStart = unsafe extern "C" fn(*mut c_void) -> i32;
type ScFiberResume = unsafe extern "C" fn(*mut c_void, u64) -> i32;

struct ImportCtx {
    module: Arc<Module>,
    host: Option<*mut (dyn Host + 'static)>,
    mem_ptr: ScMemPtr,
    mem_len: ScMemLen,
    rt: *mut c_void,
    trap: Option<String>,
}

fn mangle(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            s.push(c);
        } else {
            s.push_str(&format!("_{:02x}", c as u32));
        }
    }
    s
}

fn encode(v: &Val) -> u64 {
    match v {
        Val::I32(x) => *x as u32 as u64,
        Val::I64(x) => *x as u64,
        Val::F32(x) => x.to_bits() as u64,
        Val::F64(x) => x.to_bits(),
    }
}

fn decode(raw: u64, t: ValType) -> Val {
    match t {
        ValType::I32 => Val::I32(raw as u32 as i32),
        ValType::I64 => Val::I64(raw as i64),
        ValType::F32 => Val::F32(f32::from_bits(raw as u32)),
        ValType::F64 => Val::F64(f64::from_bits(raw)),
    }
}

/// Erase the borrow lifetime of the host pointer: the pointer is only valid
/// for the duration of one native call (set before, cleared after).
fn erase_host(h: &mut dyn Host) -> *mut (dyn Host + 'static) {
    unsafe { std::mem::transmute::<*mut dyn Host, *mut (dyn Host + 'static)>(h as *mut dyn Host) }
}

unsafe extern "C" fn native_import(
    user: *mut c_void,
    idx: u32,
    a: *mut u64,
    status: *mut i32,
) -> u64 {
    let ctx = &mut *(user as *mut ImportCtx);
    *status = 0;
    let host: &mut dyn Host = match ctx.host.as_mut() {
        Some(h) => &mut **h,
        None => return 0,
    };
    let imp = match ctx.module.imports().get(idx as usize) {
        Some(i) => i,
        None => return 0,
    };
    let n = imp.params.len();
    let mut args: Vec<Val> = Vec::with_capacity(n);
    for (k, t) in imp.params.iter().enumerate() {
        args.push(decode(*a.add(k), *t));
    }
    let mlen = (ctx.mem_len)(ctx.rt) as usize;
    let mem = std::slice::from_raw_parts_mut((ctx.mem_ptr)(ctx.rt), mlen);
    match host.call(&imp.module, &imp.name, &args, mem) {
        Ok(HostAction::Return(vals)) => vals.first().map(encode).unwrap_or(0),
        Ok(HostAction::Suspend) => {
            *status = 1;
            0
        }
        Err(t) => {
            ctx.trap = Some(t.message);
            *status = 2;
            0
        }
    }
}

#[derive(Clone, Copy)]
struct ExportInfo {
    wrapper: ScExp,
    n_params: usize,
    n_results: u8,
    /// Result types inline (max 4; MVP exports have at most one result):
    /// copying the descriptor per call keeps `call_into` allocation-free.
    results: [ValType; 4],
}

pub struct NativeInstance {
    lib: *mut c_void,
    rt: *mut c_void,
    module: Arc<Module>,
    ctx: Box<ImportCtx>,
    f_destroy: ScDestroy,
    f_mem_ptr: ScMemPtr,
    f_mem_len: ScMemLen,
    f_mem_pages: ScMemPages,
    f_trap_msg: ScTrapMsg,
    f_fiber_start: Option<ScFiberStart>,
    f_fiber_resume: Option<ScFiberResume>,
    exports: HashMap<String, ExportInfo>,
    fiber_mode: bool,
    fiber_started: bool,
    prep_start: Option<ScPrep>,
}

impl NativeInstance {
    pub fn load(module: Arc<Module>, lib_path: &str) -> Result<NativeInstance, String> {
        unsafe {
            let lib = sys::load(lib_path)?;
            let need = |name: &str| -> Result<*mut c_void, String> {
                sys::sym(lib, name).ok_or_else(|| format!("native library lacks symbol '{}'", name))
            };
            let f_create: ScCreate = std::mem::transmute(need("sc_create")?);
            let f_destroy: ScDestroy = std::mem::transmute(need("sc_destroy")?);
            let f_mem_ptr: ScMemPtr = std::mem::transmute(need("sc_mem_ptr")?);
            let f_mem_len: ScMemLen = std::mem::transmute(need("sc_mem_len")?);
            let f_mem_pages: ScMemPages = std::mem::transmute(need("sc_mem_pages")?);
            let f_trap_msg: ScTrapMsg = std::mem::transmute(need("sc_trap_msg")?);
            let rt = f_create();
            if rt.is_null() {
                sys::unload(lib);
                return Err("sc_create returned null".into());
            }
            let mut exports = HashMap::new();
            for (name, kind) in module.exports() {
                if let stepcore_wasm::ExportKind::Func(_) = kind {
                    let sym = format!("sc_exp_{}", mangle(name));
                    let p = match sys::sym(lib, &sym) {
                        Some(p) => p,
                        None => continue,
                    };
                    let (params, results) = match module.export_signature(name) {
                        Some(s) => s,
                        None => continue,
                    };
                    if results.len() > 4 {
                        continue;
                    }
                    let mut rt = [ValType::I32; 4];
                    for (k, t) in results.iter().enumerate() {
                        rt[k] = *t;
                    }
                    exports.insert(
                        name.clone(),
                        ExportInfo {
                            wrapper: std::mem::transmute::<*mut c_void, ScExp>(p),
                            n_params: params.len(),
                            n_results: results.len() as u8,
                            results: rt,
                        },
                    );
                }
            }
            let fiber_mode = !module.imports().is_empty();
            let prep_start = sys::sym(lib, &format!("sc_prep__start"))
                .map(|p| std::mem::transmute::<*mut c_void, ScPrep>(p));
            let f_fiber_start = sys::sym(lib, "sc_fiber_start")
                .map(|p| std::mem::transmute::<*mut c_void, ScFiberStart>(p));
            let f_fiber_resume = sys::sym(lib, "sc_fiber_resume")
                .map(|p| std::mem::transmute::<*mut c_void, ScFiberResume>(p));
            let mut ctx = Box::new(ImportCtx {
                module: module.clone(),
                host: None,
                mem_ptr: f_mem_ptr,
                mem_len: f_mem_len,
                rt,
                trap: None,
            });
            if fiber_mode {
                if let Some(set_import) = sys::sym(lib, "sc_set_import") {
                    let set_import: ScSetImport = std::mem::transmute(set_import);
                    set_import(
                        rt,
                        (&mut *ctx as *mut ImportCtx) as *mut c_void,
                        native_import,
                    );
                }
            }
            Ok(NativeInstance {
                lib,
                rt,
                module,
                ctx,
                f_destroy,
                f_mem_ptr,
                f_mem_len,
                f_mem_pages,
                f_trap_msg,
                f_fiber_start,
                f_fiber_resume,
                exports,
                fiber_mode,
                fiber_started: false,
                prep_start,
            })
        }
    }

    pub fn memory(&self) -> &[u8] {
        unsafe {
            let p = (self.f_mem_ptr)(self.rt);
            let len = (self.f_mem_len)(self.rt) as usize;
            std::slice::from_raw_parts(p, len)
        }
    }

    pub fn memory_mut(&mut self) -> &mut [u8] {
        unsafe {
            let p = (self.f_mem_ptr)(self.rt);
            let len = (self.f_mem_len)(self.rt) as usize;
            std::slice::from_raw_parts_mut(p, len)
        }
    }

    pub fn memory_pages(&self) -> u32 {
        unsafe { (self.f_mem_pages)(self.rt) }
    }

    fn trap_string(&self) -> Option<String> {
        unsafe {
            let p = (self.f_trap_msg)(self.rt);
            if p.is_null() {
                return None;
            }
            let c = std::ffi::CStr::from_ptr(p);
            let s = c.to_string_lossy().into_owned();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        }
    }

    fn invoke_wrapper(
        &mut self,
        info: &ExportInfo,
        args: &[Val],
        host: &mut dyn Host,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        if args.len() != info.n_params || info.n_params > 16 {
            return Err(Trap::new(format!(
                "native: export expects {} params (got {}, max 16)",
                info.n_params,
                args.len()
            )));
        }
        let mut io = [0u64; 16];
        for (k, a) in args.iter().enumerate() {
            io[k] = encode(a);
        }
        self.ctx.host = Some(erase_host(host));
        self.ctx.trap = None;
        let rc = unsafe { (info.wrapper)(self.rt, io.as_mut_ptr()) };
        self.ctx.host = None;
        if let Some(t) = self.ctx.trap.take() {
            return Err(Trap::new(t));
        }
        if rc != 0 {
            return Err(Trap::new(
                self.trap_string().unwrap_or_else(|| "native trap".into()),
            ));
        }
        out.clear();
        for k in 0..info.n_results as usize {
            out.push(decode(io[k], info.results[k]));
        }
        Ok(CallStatus::Returned)
    }

    pub fn call_into(
        &mut self,
        name: &str,
        args: &[Val],
        host: &mut dyn Host,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        if self.fiber_mode && name == "_start" && !self.fiber_started {
            return self.fiber_start(host);
        }
        let info = *self
            .exports
            .get(name)
            .ok_or_else(|| Trap::new(format!("native: module has no export '{}'", name)))?;
        self.invoke_wrapper(&info, args, host, out)
    }

    fn fiber_start(&mut self, host: &mut dyn Host) -> Result<CallStatus, Trap> {
        let start = match self.f_fiber_start {
            Some(f) => f,
            None => return Err(Trap::new("native: library has no fiber support")),
        };
        if let Some(prep) = self.prep_start {
            unsafe { prep(self.rt) };
        }
        self.fiber_started = true;
        self.ctx.host = Some(erase_host(host));
        self.ctx.trap = None;
        let kind = unsafe { start(self.rt) };
        self.ctx.host = None;
        if let Some(t) = self.ctx.trap.take() {
            return Err(Trap::new(t));
        }
        if let Some(msg) = self.trap_string() {
            return Err(Trap::new(msg));
        }
        if kind == 1 {
            Ok(CallStatus::Returned)
        } else {
            Ok(CallStatus::Suspended)
        }
    }

    pub fn resume_into(
        &mut self,
        args: &[Val],
        host: &mut dyn Host,
        out: &mut Vec<Val>,
    ) -> Result<CallStatus, Trap> {
        let resume = match self.f_fiber_resume {
            Some(f) => f,
            None => return Err(Trap::new("native: resume without fiber")),
        };
        if !self.fiber_started {
            return Err(Trap::new("native: resume before start"));
        }
        let raw = args.first().map(encode).unwrap_or(0);
        self.ctx.host = Some(erase_host(host));
        self.ctx.trap = None;
        let kind = unsafe { resume(self.rt, raw) };
        self.ctx.host = None;
        if let Some(t) = self.ctx.trap.take() {
            return Err(Trap::new(t));
        }
        if let Some(msg) = self.trap_string() {
            return Err(Trap::new(msg));
        }
        out.clear();
        if kind == 1 {
            Ok(CallStatus::Returned)
        } else {
            Ok(CallStatus::Suspended)
        }
    }

    /// Names of all exports callable through this instance (diagnostics/tests).
    pub fn exports(&self) -> Vec<String> {
        let mut v: Vec<String> = self.exports.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn module(&self) -> &Arc<Module> {
        &self.module
    }
}

impl Drop for NativeInstance {
    fn drop(&mut self) {
        unsafe {
            (self.f_destroy)(self.rt);
            sys::unload(self.lib);
        }
    }
}
