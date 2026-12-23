//! Wasmtime 51, pinned fuel policy. No ambient WASI, no serialized native modules.
use coglet_engine::{
    Admission, Engine, Error, GuestMemory, Host, Instance, Limits, Metadata, Result, StepBudget,
    StepInput, StepOutcome, admit_with,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use wasmtime::{
    Caller, Config, EngineWeak, Extern, InstancePre, Linker, Memory, ResourceLimiter, Store,
    UpdateDeadline, Val,
};
pub const COMPUTE_MODE: &str = "wasmtime-51.0.0-cranelift-fuel-v1";
pub const BUILD: &str = "wasmtime-51.0.0-cranelift-fuel-v1";
#[cfg(test)]
mod growth_tests {
    use super::*;
    #[test]
    fn permitted_allocation_failure_rolls_back_and_aborts() {
        let mut b = Bound {
            pages: 32,
            bytes: 1024 * 1024,
            used: 65536,
            memory_charge: 0,
            table_charge: 0,
        };
        assert!(b.memory_growing(65536, 131072, Some(131072)).unwrap());
        let e = b
            .memory_grow_failed(Error::MemoryExhausted.into())
            .unwrap_err();
        assert_eq!(map_error(e), Error::MemoryExhausted);
        assert_eq!(b.used, 65536);
        assert!(b.table_growing(0, 100, Some(100)).unwrap());
        let e = b
            .table_grow_failed(Error::MemoryExhausted.into())
            .unwrap_err();
        assert_eq!(map_error(e), Error::MemoryExhausted);
        assert_eq!(b.used, 65536);
    }
}
#[derive(Default, Clone, Copy)]
pub struct Wasmtime {
    allow_db: bool,
    allow_read: bool,
}
/// Compiled once by `load`. Any number may stay loaded, and steps of different or
/// equal modules run in parallel: every step owns its store.
#[derive(Clone)]
pub struct Module(Arc<Compiled>);
struct Compiled {
    bytes: Box<[u8]>,
    pre: InstancePre<State>,
    /// Static admission proof key; mode, compute and deadline are never cached.
    memory_pages: u32,
    runtime_bytes: u32,
    stack_bytes: u32,
    admission: Admission,
}
pub struct WasmtimeInstance {
    module: Module,
    limits: Limits,
}
/// How often running guests compare the clock with their own deadline.
const TICK: Duration = Duration::from_millis(1);
/// Modules share one engine per stack size, which is an engine-wide setting. An
/// engine and its ticker thread end with the last module compiled for them.
fn engine(stack_bytes: u32) -> Result<wasmtime::Engine> {
    static ENGINES: Mutex<Option<HashMap<u32, EngineWeak>>> = Mutex::new(None);
    let mut engines = ENGINES.lock().unwrap_or_else(|e| e.into_inner());
    let engines = engines.get_or_insert_default();
    engines.retain(|_, engine| engine.upgrade().is_some());
    if let Some(engine) = engines.get(&stack_bytes).and_then(EngineWeak::upgrade) {
        return Ok(engine);
    }
    let mut config = Config::new();
    // Shared admission enforces the exact frozen feature set.
    config
        .consume_fuel(true)
        .epoch_interruption(true)
        .max_wasm_stack(stack_bytes as usize)
        .wasm_backtrace_max_frames(std::num::NonZeroUsize::new(5))
        .wasm_relaxed_simd(false)
        .wasm_simd(false)
        .wasm_memory64(false)
        .wasm_multi_memory(false)
        .cranelift_nan_canonicalization(false);
    let engine = wasmtime::Engine::new(&config).map_err(|e| Error::Trap(e.to_string()))?;
    let weak = engine.weak();
    std::thread::Builder::new()
        .name("wasmtime-deadline".into())
        .stack_size(128 * 1024)
        .spawn({
            let weak = weak.clone();
            move || {
                while let Some(engine) = weak.upgrade() {
                    engine.increment_epoch();
                    drop(engine);
                    std::thread::sleep(TICK);
                }
            }
        })
        .map_err(|e| Error::Trap(e.to_string()))?;
    engines.insert(stack_bytes, weak);
    Ok(engine)
}
impl Module {
    fn compile(wasm: &[u8], limits: &Limits, admission: Admission) -> Result<Self> {
        admit_with(wasm, limits, admission)?;
        let engine = engine(limits.stack_bytes)?;
        let module = wasmtime::Module::new(&engine, wasm).map_err(|_| Error::UnqualifiedModule)?;
        let mut linker = Linker::new(&engine);
        linker.allow_shadowing(true); // A module may import one function twice.
        for import in module.imports() {
            let wasmtime::ExternType::Func(ty) = import.ty() else {
                return Err(Error::UnqualifiedModule);
            };
            let (module, name) = (import.module().to_owned(), import.name().to_owned());
            linker
                .func_new(import.module(), import.name(), ty, move |c, a, r| {
                    host_call(c, &module, &name, a, r)
                })
                .map_err(map_error)?;
        }
        Ok(Self(Arc::new(Compiled {
            bytes: wasm.into(),
            pre: linker
                .instantiate_pre(&module)
                .map_err(|_| Error::UnqualifiedModule)?,
            memory_pages: limits.memory_pages,
            runtime_bytes: limits.runtime_bytes,
            stack_bytes: limits.stack_bytes,
            admission,
        })))
    }
}
fn check(l: &Limits) -> Result<()> {
    if l.compute_mode != COMPUTE_MODE {
        return Err(Error::UnsupportedMode);
    }
    if l.compute == 0
        || l.compute > i32::MAX as u64
        || l.host_bytes == 0
        || l.memory_pages == 0
        || l.memory_pages > 65536
        || l.runtime_bytes < 1024 * 1024
        || l.runtime_bytes > 256 * 1024 * 1024
        || l.stack_bytes < 16384
        || l.stack_bytes > 1024 * 1024
    {
        return Err(Error::InvalidArgument);
    }
    if Instant::now() >= l.deadline {
        return Err(Error::DeadlineExceeded);
    }
    Ok(())
}
impl Wasmtime {
    /// Explicit ABI 0.2 `coglet_v0.db` import. Frozen ABI 0.1 engines never set this.
    #[must_use]
    pub fn allow_db(self) -> Self {
        Self {
            allow_db: true,
            ..self
        }
    }
    /// Explicit ABI 1.2 staged-read import; does not enable runtime dispatch.
    #[must_use]
    pub fn allow_read(self) -> Self {
        Self {
            allow_read: true,
            ..self
        }
    }
    pub fn admission(&self) -> Admission {
        Admission {
            allow_db: self.allow_db,
            allow_read: self.allow_read,
        }
    }
}
impl Engine for Wasmtime {
    type Module = Module;
    type Instance = WasmtimeInstance;
    fn metadata(&self) -> Metadata {
        Metadata {
            engine: "wasmtime",
            build: BUILD,
            compute_mode: COMPUTE_MODE,
            deterministic_compute: true,
            deadline_interrupt: true,
        }
    }
    fn load(&self, wasm: &[u8], limits: &Limits) -> Result<Module> {
        check(limits)?;
        let module = Module::compile(wasm, limits, self.admission())?;
        check(limits)?;
        Ok(module)
    }
    fn instantiate(&self, module: &Module, limits: Limits) -> Result<WasmtimeInstance> {
        check(&limits)?;
        let loaded = &module.0;
        let module = if loaded.stack_bytes != limits.stack_bytes {
            Module::compile(&loaded.bytes, &limits, self.admission())?
        } else {
            // The proof is reusable only under the exact static policy it was made for.
            if loaded.memory_pages != limits.memory_pages
                || loaded.runtime_bytes != limits.runtime_bytes
                || loaded.admission != self.admission()
            {
                admit_with(&loaded.bytes, &limits, self.admission())?;
            }
            module.clone()
        };
        check(&limits)?;
        Ok(WasmtimeInstance { module, limits })
    }
}
struct Bound {
    pages: usize,
    bytes: usize,
    used: usize,
    memory_charge: usize,
    table_charge: usize,
}
impl ResourceLimiter for Bound {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.memory_charge = 0;
        if desired > self.pages * 65536 || maximum.is_some_and(|m| desired > m) {
            return Ok(false);
        }
        let delta = desired - current;
        let next = self.used.saturating_add(delta);
        if next > self.bytes {
            return Ok(false);
        }
        self.used = next;
        self.memory_charge = delta;
        Ok(true)
    }
    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.table_charge = 0;
        if maximum.is_some_and(|m| desired > m) {
            return Ok(false);
        }
        let delta = (desired - current).saturating_mul(16);
        let next = self.used.saturating_add(delta);
        if next > self.bytes {
            return Ok(false);
        }
        self.used = next;
        self.table_charge = delta;
        Ok(true)
    }
    fn memory_grow_failed(&mut self, _: wasmtime::Error) -> wasmtime::Result<()> {
        self.used = self
            .used
            .saturating_sub(std::mem::take(&mut self.memory_charge));
        // Wasmtime can report invalid-size failure without a preceding callback.
        // Abort the store; never continue with an ambiguous provisional charge.
        Err(Error::MemoryExhausted.into())
    }
    fn table_grow_failed(&mut self, _: wasmtime::Error) -> wasmtime::Result<()> {
        self.used = self
            .used
            .saturating_sub(std::mem::take(&mut self.table_charge));
        Err(Error::MemoryExhausted.into())
    }
    fn instances(&self) -> usize {
        1
    }
    fn memories(&self) -> usize {
        1
    }
    fn tables(&self) -> usize {
        1
    }
}
// Private store state never escapes handle. Wasmtime requires 'static store data;
// this pointer addresses handle's scoped host-reference slot.
struct State {
    host: *mut std::ffi::c_void,
    budget: StepBudget,
    last_fuel: u64,
    bound: Bound,
}
struct CopyMemory<'a> {
    bytes: &'a mut [u8],
    remaining: u64,
    used: Cell<u64>,
    fault: RefCell<Option<Error>>,
    deadline: Instant,
}
impl CopyMemory<'_> {
    fn range(&self, ptr: u32, len: usize) -> Result<std::ops::Range<usize>> {
        let attempt = || {
            if let Some(e) = self.fault.borrow().as_ref() {
                return Err(e.clone());
            }
            if Instant::now() >= self.deadline {
                return Err(Error::DeadlineExceeded);
            }
            let end = u64::from(ptr)
                .checked_add(len as u64)
                .ok_or(Error::InvalidPointer)?;
            if end > self.bytes.len() as u64 || end > u64::from(u32::MAX) + 1 {
                return Err(Error::InvalidPointer);
            }
            let used = self
                .used
                .get()
                .checked_add(len as u64)
                .ok_or(Error::HostBytesExhausted)?;
            if used > self.remaining {
                return Err(Error::HostBytesExhausted);
            }
            self.used.set(used);
            Ok(ptr as usize..end as usize)
        };
        let result = attempt();
        if let Err(e) = &result {
            self.fault.borrow_mut().get_or_insert(e.clone());
        }
        result
    }
}
impl GuestMemory for CopyMemory<'_> {
    fn read(&self, ptr: u32, len: u32) -> Result<Vec<u8>> {
        Ok(self.bytes[self.range(ptr, len as usize)?].to_vec())
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<()> {
        let r = self.range(ptr, bytes.len())?;
        self.bytes[r].copy_from_slice(bytes);
        Ok(())
    }
    fn memory_len(&self) -> u64 {
        self.bytes.len() as u64
    }
}
fn sync_budget(caller: &mut Caller<'_, State>) -> Result<()> {
    let fuel = caller.get_fuel().map_err(|e| Error::Trap(e.to_string()))?;
    let used = caller
        .data()
        .last_fuel
        .checked_sub(fuel)
        .ok_or(Error::ComputeExhausted)?;
    caller.data_mut().budget.charge_compute(used)?;
    caller.data_mut().last_fuel = fuel;
    Ok(())
}
fn host_call(
    mut caller: Caller<'_, State>,
    module: &str,
    name: &str,
    args: &[Val],
    results: &mut [Val],
) -> wasmtime::Result<()> {
    sync_budget(&mut caller)?;
    let args: Vec<u64> = args
        .iter()
        .map(|a| match a {
            Val::I32(v) => *v as u32 as u64,
            Val::I64(v) => *v as u64,
            _ => unreachable!(),
        })
        .collect();
    if module == "wasi_snapshot_preview1" && name == "proc_exit" {
        return Err(Error::GuestExit(args[0] as u32).into());
    }
    let mem = caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or(Error::InvalidPointer)?;
    let (bytes, state) = mem.data_and_store_mut(&mut caller);
    let mut memory = CopyMemory {
        bytes,
        remaining: state.budget.host_bytes_remaining(),
        used: Cell::new(0),
        fault: RefCell::new(None),
        deadline: state.budget.deadline(),
    };
    // SAFETY: handle owns the referenced slot until every store is dropped;
    // callbacks are synchronous, no async support/reentry or pointer publication.
    let host = unsafe { &mut *state.host.cast::<&mut dyn Host>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        host.call(module, name, &args, &mut memory, &mut state.budget)
    }))
    .map_err(|_| Error::Trap("host panicked".into()))?;
    state.budget.charge_host_bytes(memory.used.get())?;
    if let Some(e) = memory.fault.take() {
        return Err(e.into());
    }
    let value = result?;
    state.budget.before_guest_call()?;
    let remaining = state.budget.compute_remaining();
    caller.set_fuel(remaining)?;
    caller.data_mut().last_fuel = remaining;
    results[0] = Val::I32(value as i32);
    Ok(())
}
fn map_error(e: wasmtime::Error) -> Error {
    if let Some(e) = e.downcast_ref::<Error>() {
        return e.clone();
    }
    match e.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel) => Error::ComputeExhausted,
        Some(wasmtime::Trap::Interrupt) => Error::DeadlineExceeded,
        Some(wasmtime::Trap::StackOverflow) => Error::MemoryExhausted,
        Some(trap) => Error::Trap(format!("{trap}{}", place(&e))),
        None => Error::Trap(e.to_string()),
    }
}
/// Where in the guest it was. The names are the guest's own and of any length.
fn place(e: &wasmtime::Error) -> String {
    let Some(trace) = e.downcast_ref::<wasmtime::WasmBacktrace>() else {
        return String::new();
    };
    let frames = trace.frames().iter().map(|frame| match frame.func_name() {
        Some(name) => name
            .chars()
            .take(100)
            .flat_map(char::escape_default)
            .collect(),
        None => format!("function {}", frame.func_index()),
    });
    format!(" in {}", frames.collect::<Vec<String>>().join(" < "))
}
impl Instance for WasmtimeInstance {
    fn handle(self, input: StepInput, host: &mut dyn Host) -> StepOutcome {
        let mut used = 0;
        let mut host_used = 0;
        let mut host_slot = host;
        let host = (&mut host_slot as *mut &mut dyn Host).cast::<std::ffi::c_void>();
        let execute = || -> Result<(Store<State>, Result<()>)> {
            check(&self.limits)?;
            if input.events.is_empty()
                || input.events.len() > u32::MAX as usize
                || input.events.len() as u64 > self.limits.host_bytes
            {
                return Err(Error::InvalidArgument);
            }
            let l = &self.limits;
            let budget = StepBudget::new(l.compute, l.host_bytes, l.deadline)?;
            let pre = &self.module.0.pre;
            let mut store = Store::new(
                pre.module().engine(),
                State {
                    host,
                    budget,
                    last_fuel: l.compute,
                    bound: Bound {
                        pages: l.memory_pages as usize,
                        bytes: l.runtime_bytes as usize,
                        used: 0,
                        memory_charge: 0,
                        table_charge: 0,
                    },
                },
            );
            store.limiter(|s| &mut s.bound);
            store.set_fuel(l.compute).map_err(map_error)?;
            // Each tick only makes the guest look at its own absolute deadline.
            store.set_epoch_deadline(1);
            store.epoch_deadline_callback(|store| {
                Ok(if store.data().budget.check_deadline().is_ok() {
                    UpdateDeadline::Continue(1)
                } else {
                    UpdateDeadline::Interrupt
                })
            });
            let result = (|| -> Result<()> {
                store.data().budget.before_guest_call()?;
                let instance = pre
                    .instantiate(&mut store)
                    .map_err(|_| Error::MemoryExhausted)?;
                let call_check = |s: &Store<State>| -> Result<()> {
                    s.data().budget.check_deadline()?;
                    if s.get_fuel().map_err(|e| Error::Trap(e.to_string()))? == 0 {
                        return Err(Error::ComputeExhausted);
                    }
                    Ok(())
                };
                if let Some(f) = instance
                    .get_func(&mut store, "_initialize")
                    .or_else(|| instance.get_func(&mut store, "__wasm_call_ctors"))
                {
                    call_check(&store)?;
                    f.typed::<(), ()>(&store)
                        .map_err(map_error)?
                        .call(&mut store, ())
                        .map_err(map_error)?;
                }
                call_check(&store)?;
                let ptr = instance
                    .get_typed_func::<i32, i32>(&mut store, "abi_alloc")
                    .map_err(map_error)?
                    .call(&mut store, input.events.len() as i32)
                    .map_err(map_error)? as u32;
                let memory: Memory = instance
                    .get_memory(&mut store, "memory")
                    .ok_or(Error::InvalidPointer)?;
                store
                    .data_mut()
                    .budget
                    .charge_host_bytes(input.events.len() as u64)?;
                memory
                    .write(&mut store, ptr as usize, &input.events)
                    .map_err(|_| Error::InvalidPointer)?;
                call_check(&store)?;
                let result = instance
                    .get_typed_func::<(i32, i32, i64, i64, i64), i32>(&mut store, "handle")
                    .map_err(map_error)?
                    .call(
                        &mut store,
                        (
                            ptr as i32,
                            input.events.len() as i32,
                            input.step as i64,
                            input.logical_time as i64,
                            input.seed as i64,
                        ),
                    )
                    .map_err(map_error)?;
                store.data().budget.check_deadline()?;
                if result != 0 {
                    return Err(Error::GuestReturn(result as u32));
                }
                Ok(())
            })();
            Ok((store, result))
        };
        let result = match execute() {
            Ok((store, result)) => {
                let fuel = store.get_fuel().unwrap_or(0);
                used = store.data().budget.compute_used()
                    + store.data().last_fuel.saturating_sub(fuel);
                host_used = store.data().budget.host_bytes_used();
                result
            }
            Err(e) => Err(e),
        };
        StepOutcome {
            result,
            compute_used: used,
            host_bytes_used: host_used,
        }
    }
}
