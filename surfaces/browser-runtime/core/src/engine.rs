//! `coglet_engine::Engine` backed by the browser's own WebAssembly engine.
//!
//! This module runs inside the runtime core's instance. A guest is a second,
//! separate instance that JavaScript creates from bytes we hand over; its
//! memory is never shared with the core. Guest imports come back in through
//! `coglet_guest_call`, which copies through bounds-checked host functions.
use crate::meter;
use coglet_engine::{
    Engine, Error, GuestMemory, Host, Instance, Limits, Metadata, Result, StepBudget, StepInput,
    StepOutcome, admit, guest_range,
};
use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};
use wasmparser::{FuncType, Parser, Payload, TypeRef, ValType};

pub const COMPUTE_MODE: &str = "browser-block-fuel-v1";
const MAX_ARGS: usize = 16;

#[link(wasm_import_module = "coglet_browser")]
unsafe extern "C" {
    /// Compile, instantiate and drive one step. Returns a `RUN_*` code; fuel
    /// left at the end is stored through `fuel_left`.
    #[allow(clippy::too_many_arguments)]
    fn guest_run(
        module: u32,
        wasm: *const u8,
        wasm_len: usize,
        attempt: *mut Attempt<'static>,
        events: *const u8,
        events_len: usize,
        step: i64,
        logical_time: i64,
        seed: i64,
        fuel: i64,
        fuel_left: *mut i64,
        detail: *mut u32,
    ) -> i32;
    fn guest_memory_len() -> f64;
    fn guest_read(ptr: u32, len: u32, into: *mut u8);
    fn guest_write(ptr: u32, len: u32, from: *const u8);
}

const RUN_RETURNED: i32 = 0;
const RUN_HOST_ABORT: i32 = 1;
const RUN_TRAP: i32 = 2;
const RUN_STACK: i32 = 3;
const RUN_BAD_ALLOC: i32 = 4;
const RUN_REFUSED: i32 = 5;

struct Import {
    module: String,
    name: String,
    params: Vec<ValType>,
}

struct Attempt<'a> {
    host: &'a mut dyn Host,
    imports: &'a [Import],
    budget: StepBudget,
    fuel_seen: u64,
    error: Option<Error>,
    args: [u64; MAX_ARGS],
}

struct Memory {
    len: u64,
    remaining: u64,
    used: std::cell::Cell<u64>,
    fault: std::cell::RefCell<Option<Error>>,
}
impl Memory {
    fn check(&self, ptr: u32, len: u32) -> Result<()> {
        if let Some(error) = self.fault.borrow().as_ref() {
            return Err(error.clone());
        }
        let used = self.used.get() + u64::from(len);
        let result = guest_range(ptr, len, self.len).and_then(|_| {
            if used > self.remaining {
                Err(Error::HostBytesExhausted)
            } else {
                Ok(())
            }
        });
        match &result {
            Ok(()) => self.used.set(used),
            Err(error) => *self.fault.borrow_mut() = Some(error.clone()),
        }
        result
    }
}
impl GuestMemory for Memory {
    fn read(&self, ptr: u32, len: u32) -> Result<Vec<u8>> {
        self.check(ptr, len)?;
        let mut out = vec![0; len as usize];
        // SAFETY: the range was checked against the live guest memory and
        // `out` is exactly `len` writable bytes. Guest code is not running.
        unsafe { guest_read(ptr, len, out.as_mut_ptr()) };
        Ok(out)
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<()> {
        let len = u32::try_from(bytes.len()).map_err(|_| Error::InvalidPointer)?;
        self.check(ptr, len)?;
        // SAFETY: as above, with `bytes` readable for `len`.
        unsafe { guest_write(ptr, len, bytes.as_ptr()) };
        Ok(())
    }
    fn memory_len(&self) -> u64 {
        self.len
    }
}

impl Attempt<'_> {
    fn sync_fuel(&mut self, left: i64) -> Result<()> {
        let left = u64::try_from(left).map_err(|_| Error::ComputeExhausted)?;
        let used = self.fuel_seen.saturating_sub(left);
        self.fuel_seen = left;
        self.budget.charge_compute(used)
    }
    fn call(&mut self, index: usize, fuel: i64) -> Result<u32> {
        self.sync_fuel(fuel)?;
        let import = self.imports.get(index).ok_or(Error::UnqualifiedModule)?;
        let args: Vec<u64> = import
            .params
            .iter()
            .zip(self.args)
            .map(|(ty, raw)| match ty {
                ValType::I32 => raw & 0xffff_ffff,
                _ => raw,
            })
            .collect();
        if import.name == "proc_exit" {
            return Err(Error::GuestExit(args[0] as u32));
        }
        // SAFETY: only reads the current guest memory size.
        let len = unsafe { guest_memory_len() } as u64;
        let mut memory = Memory {
            len,
            remaining: self.budget.host_bytes_remaining(),
            used: Default::default(),
            fault: Default::default(),
        };
        let result = self.host.call(
            &import.module,
            &import.name,
            &args,
            &mut memory,
            &mut self.budget,
        );
        self.budget.charge_host_bytes(memory.used.get())?;
        if let Some(error) = memory.fault.take() {
            return Err(error);
        }
        let value = result?;
        self.budget.before_guest_call()?;
        Ok(value)
    }
}

/// Where JavaScript stores a guest call's raw arguments.
///
/// # Safety
/// `attempt` must be the pointer passed to the current `guest_run`.
#[unsafe(no_mangle)]
unsafe extern "C" fn coglet_guest_args(attempt: *mut Attempt<'static>) -> *mut u64 {
    // SAFETY: see above; the attempt outlives `guest_run`.
    unsafe { (&raw mut (*attempt).args).cast() }
}

/// One guest import call. Returns the u32 result, or -1 to abort the guest.
///
/// # Safety
/// As for [`coglet_guest_args`]. Calls are synchronous and never nest, because
/// host functions do not reenter the guest.
#[unsafe(no_mangle)]
unsafe extern "C" fn coglet_guest_call(
    attempt: *mut Attempt<'static>,
    index: u32,
    fuel: i64,
) -> i64 {
    // SAFETY: see above.
    let attempt = unsafe { &mut *attempt };
    match attempt.call(index as usize, fuel) {
        Ok(value) => i64::from(value),
        Err(error) => {
            attempt.error = Some(error);
            -1
        }
    }
}

/// Clones share one most-recent module. A graph's members use identical code;
/// admission still runs with each member's limits, but fuel rewriting and the
/// browser's compilation need only happen once. The cache dies with the engine.
#[derive(Clone, Default)]
pub struct Browser(std::rc::Rc<std::cell::RefCell<Option<Module>>>);

#[derive(Clone)]
pub struct Module {
    /// Names this module's code to JavaScript, which compiles it once.
    id: u32,
    original: std::rc::Rc<[u8]>,
    metered: std::rc::Rc<[u8]>,
    /// The limits that admission read when the module was loaded.
    admitted: (u32, u32),
    imports: std::rc::Rc<[Import]>,
}
pub struct BrowserInstance {
    id: u32,
    metered: std::rc::Rc<[u8]>,
    imports: std::rc::Rc<[Import]>,
    limits: Limits,
}

fn check(limits: &Limits) -> Result<()> {
    if limits.compute_mode != COMPUTE_MODE {
        return Err(Error::UnsupportedMode);
    }
    if limits.compute == 0 || limits.compute > i32::MAX as u64 || limits.host_bytes == 0 {
        return Err(Error::InvalidArgument);
    }
    if Instant::now() >= limits.deadline {
        return Err(Error::DeadlineExceeded);
    }
    Ok(())
}

fn imports(wasm: &[u8]) -> Result<Vec<Import>> {
    let bad = |_| Error::UnqualifiedModule;
    let mut types: Vec<FuncType> = Vec::new();
    let mut out = Vec::new();
    for payload in Parser::new(0).parse_all(wasm) {
        match payload.map_err(bad)? {
            Payload::TypeSection(section) => {
                for ty in section.into_iter_err_on_gc_types() {
                    types.push(ty.map_err(bad)?);
                }
            }
            Payload::ImportSection(section) => {
                for import in section.into_imports() {
                    let import = import.map_err(bad)?;
                    let TypeRef::Func(ty) = import.ty else {
                        return Err(Error::UnqualifiedModule);
                    };
                    let ty = types.get(ty as usize).ok_or(Error::UnqualifiedModule)?;
                    out.push(Import {
                        module: import.module.into(),
                        name: import.name.into(),
                        params: ty.params().to_vec(),
                    });
                }
            }
            _ => {}
        }
    }
    if out.iter().any(|i| i.params.len() > MAX_ARGS) {
        return Err(Error::UnqualifiedModule);
    }
    Ok(out)
}

impl Engine for Browser {
    type Module = Module;
    type Instance = BrowserInstance;
    fn metadata(&self) -> Metadata {
        Metadata {
            engine: "browser",
            build: COMPUTE_MODE,
            compute_mode: COMPUTE_MODE,
            deterministic_compute: true,
            // Fuel bounds a step. Only terminating the Worker stops one early.
            deadline_interrupt: false,
        }
    }
    fn load(&self, wasm: &[u8], limits: &Limits) -> Result<Module> {
        check(limits)?;
        admit(wasm, limits)?;
        if let Some(module) = self
            .0
            .borrow()
            .as_ref()
            .filter(|m| m.original.as_ref() == wasm)
        {
            let mut module = module.clone();
            module.admitted = (limits.memory_pages, limits.runtime_bytes);
            return Ok(module);
        }
        static LOADED: AtomicU32 = AtomicU32::new(0);
        let module = Module {
            id: LOADED.fetch_add(1, Ordering::Relaxed),
            original: wasm.into(),
            metered: meter::meter(wasm)
                .map_err(|_| Error::UnqualifiedModule)?
                .into(),
            admitted: (limits.memory_pages, limits.runtime_bytes),
            imports: imports(wasm)?.into(),
        };
        *self.0.borrow_mut() = Some(module.clone());
        Ok(module)
    }
    fn instantiate(&self, module: &Module, limits: Limits) -> Result<BrowserInstance> {
        check(&limits)?;
        // Admission reads these two limits, both as upper bounds, and the code,
        // which has not changed. So only a tighter one can change its answer.
        let (memory_pages, runtime_bytes) = module.admitted;
        if limits.memory_pages < memory_pages || limits.runtime_bytes < runtime_bytes {
            admit(&module.original, &limits)?;
        }
        Ok(BrowserInstance {
            id: module.id,
            metered: module.metered.clone(),
            imports: module.imports.clone(),
            limits,
        })
    }
}

impl Instance for BrowserInstance {
    fn handle(self, input: StepInput, host: &mut dyn Host) -> StepOutcome {
        let refused = |error| StepOutcome {
            result: Err(error),
            compute_used: 0,
            host_bytes_used: 0,
        };
        let limits = &self.limits;
        let mut budget = match StepBudget::new(limits.compute, limits.host_bytes, limits.deadline) {
            Ok(budget) => budget,
            Err(error) => return refused(error),
        };
        if let Err(error) = budget.charge_host_bytes(input.events.len() as u64) {
            return refused(error);
        }
        let mut attempt = Attempt {
            host,
            imports: &self.imports,
            budget,
            fuel_seen: limits.compute,
            error: None,
            args: [0; MAX_ARGS],
        };
        let mut fuel_left = 0i64;
        let mut detail = 0u32;
        // SAFETY: every pointer stays valid for this synchronous call. The
        // lifetime is erased only for the FFI signature; JavaScript drops the
        // pointer when `guest_run` returns.
        let code = unsafe {
            guest_run(
                self.id,
                self.metered.as_ptr(),
                self.metered.len(),
                (&raw mut attempt).cast(),
                input.events.as_ptr(),
                input.events.len(),
                input.step as i64,
                input.logical_time as i64,
                input.seed as i64,
                limits.compute as i64,
                &mut fuel_left,
                &mut detail,
            )
        };
        let fuel = attempt.sync_fuel(fuel_left);
        let result = match (attempt.error.take(), fuel, code) {
            (Some(error), _, _) => Err(error),
            (None, Err(error), _) => Err(error),
            (None, Ok(()), RUN_RETURNED) if detail == 0 => attempt.budget.check_deadline(),
            (None, Ok(()), RUN_RETURNED) => Err(Error::GuestReturn(detail)),
            (None, Ok(()), RUN_STACK) => Err(Error::MemoryExhausted),
            (None, Ok(()), RUN_BAD_ALLOC) => Err(Error::InvalidPointer),
            (None, Ok(()), RUN_REFUSED) => Err(Error::UnqualifiedModule),
            (None, Ok(()), RUN_TRAP | RUN_HOST_ABORT) => Err(Error::Trap("guest trap".into())),
            (None, Ok(()), _) => Err(Error::Trap("unknown browser engine status".into())),
        };
        let compute_used = if result == Err(Error::ComputeExhausted) {
            limits.compute
        } else {
            attempt.budget.compute_used()
        };
        StepOutcome {
            result,
            compute_used,
            host_bytes_used: attempt.budget.host_bytes_used(),
        }
    }
}
