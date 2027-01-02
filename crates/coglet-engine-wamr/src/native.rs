use super::EntryError;
use coglet_engine::{Error, GuestMemory, Host, Limits, Result, StepBudget, StepInput, StepOutcome};
use std::cell::{Cell, RefCell};
#[cfg(all(test, feature = "interpreter"))]
#[path = "lease_tests.rs"]
mod lease_tests;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    sync::{Arc, Condvar, Mutex},
    time::Instant,
};
unsafe extern "C" {
    fn ce_load(bytes: *const u8, len: u32, runtime_bytes: u32) -> *mut c_void;
    fn ce_unload(module: *mut c_void);
    fn ce_create(module: *mut c_void, stack: u32, pages: u32, import_policy: i32) -> *mut c_void;
    fn ce_call(ctx: *mut c_void, name: *const c_char, argc: u32, argv: *mut u32) -> i32;
    fn ce_has(ctx: *mut c_void, name: *const c_char) -> i32;
    fn ce_set_budget(ctx: *mut c_void, budget: i32);
    fn ce_remaining(ctx: *mut c_void) -> i32;
    fn ce_terminate(ctx: *mut c_void);
    fn ce_copy_exception(ctx: *mut c_void, output: *mut c_char, capacity: u32) -> i32;
    fn ce_write(ctx: *mut c_void, ptr: u32, bytes: *const u8, len: u32) -> i32;
    fn ce_destroy(ctx: *mut c_void);
    fn ce_read(ctx: *mut c_void, ptr: u32, bytes: *mut u8, len: u32) -> i32;
    fn ce_valid(ctx: *mut c_void, ptr: u32, len: u32) -> i32;
    fn ce_memory_size(ctx: *mut c_void) -> u64;
    fn ce_set_host(ctx: *mut c_void, state: *mut c_void);
    fn ce_host_abort(ctx: *mut c_void);
}
struct ImportState<'a> {
    ctx: *mut c_void,
    host: &'a mut dyn Host,
    budget: StepBudget,
    last_remaining: u64,
    error: Option<Error>,
}
struct Memory {
    ctx: *mut c_void,
    remaining: u64,
    used: Cell<u64>,
    fault: RefCell<Option<Error>>,
    deadline: Instant,
}
impl Memory {
    fn charge(&self, ptr: u32, len: u32) -> Result<()> {
        if let Some(error) = self.fault.borrow().as_ref() {
            return Err(error.clone());
        }
        let result = self.try_charge(ptr, len);
        if let Err(error) = &result {
            self.failure(error.clone());
        }
        result
    }
    fn failure(&self, error: Error) -> Error {
        self.fault.borrow_mut().get_or_insert(error.clone());
        error
    }
    fn try_charge(&self, ptr: u32, len: u32) -> Result<()> {
        if Instant::now() >= self.deadline {
            return Err(Error::DeadlineExceeded);
        }
        if u64::from(ptr) + u64::from(len) > u64::from(u32::MAX) + 1
            || unsafe { ce_valid(self.ctx, ptr, len) } == 0
        {
            return Err(Error::InvalidPointer);
        }
        let used = self
            .used
            .get()
            .checked_add(u64::from(len))
            .ok_or(Error::HostBytesExhausted)?;
        if used > self.remaining {
            return Err(Error::HostBytesExhausted);
        }
        self.used.set(used);
        Ok(())
    }
}
impl GuestMemory for Memory {
    fn read(&self, ptr: u32, len: u32) -> Result<Vec<u8>> {
        self.charge(ptr, len)?;
        let mut bytes = vec![0; len as usize];
        if unsafe { ce_read(self.ctx, ptr, bytes.as_mut_ptr(), len) } == 0 {
            return Err(self.failure(Error::InvalidPointer));
        }
        Ok(bytes)
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<()> {
        let len = u32::try_from(bytes.len()).map_err(|_| self.failure(Error::InvalidPointer))?;
        self.charge(ptr, len)?;
        if unsafe { ce_write(self.ctx, ptr, bytes.as_ptr(), len) } == 0 {
            return Err(self.failure(Error::InvalidPointer));
        }
        Ok(())
    }
    fn memory_len(&self) -> u64 {
        unsafe { ce_memory_size(self.ctx) }
    }
}
// Called synchronously by our registered C bridge only. No unwind crosses C.
#[unsafe(no_mangle)]
unsafe extern "C" fn ce_host_call(
    state: *mut c_void,
    module: *const c_char,
    name: *const c_char,
    args: *mut u64,
    argc: u32,
) -> u32 {
    let state = unsafe { &mut *state.cast::<ImportState<'_>>() };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<u32> {
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        let remaining = unsafe { ce_remaining(state.ctx) }.max(0) as u64;
        let consumed = state
            .last_remaining
            .checked_sub(remaining)
            .ok_or(Error::ComputeExhausted)?;
        state.budget.charge_compute(consumed)?;
        state.last_remaining = remaining;
        let module = unsafe { CStr::from_ptr(module) }
            .to_str()
            .map_err(|_| Error::InvalidArgument)?;
        let name = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(|_| Error::InvalidArgument)?;
        let args = unsafe { std::slice::from_raw_parts(args, argc as usize) };
        let owned: Vec<u64> = if module == "coglet_v0" {
            args.iter().map(|a| *a as u32 as u64).collect()
        } else {
            args.to_vec()
        };
        let args = owned.as_slice();
        let mut memory = Memory {
            ctx: state.ctx,
            remaining: state.budget.host_bytes_remaining(),
            used: Cell::new(0),
            fault: RefCell::new(None),
            deadline: state.budget.deadline(),
        };
        // proc_exit is an unconditional abort, even code zero, never host policy.
        if module == "wasi_snapshot_preview1" && name == "proc_exit" {
            return Err(Error::GuestExit(args[0] as u32));
        }
        let result = state
            .host
            .call(module, name, args, &mut memory, &mut state.budget);
        state.budget.charge_host_bytes(memory.used.get())?;
        if let Some(error) = memory.fault.take() {
            return Err(error);
        }
        state.budget.check_deadline()?;
        state.budget.before_guest_call()?;
        let remaining = state.budget.compute_remaining();
        let ffi_remaining = i32::try_from(remaining).map_err(|_| Error::InvalidArgument)?;
        if ffi_remaining <= 0 {
            return Err(Error::ComputeExhausted);
        }
        unsafe { ce_set_budget(state.ctx, ffi_remaining) };
        state.last_remaining = remaining;
        result
    }));
    match outcome {
        Ok(Ok(result)) => result,
        failed => {
            let error = match failed {
                Ok(Err(e)) => e,
                _ => Error::Trap("host panicked".into()),
            };
            state.error = Some(error);
            unsafe { ce_host_abort(state.ctx) };
            0
        }
    }
}
thread_local! { static IN_RUNTIME: Cell<bool> = const { Cell::new(false) }; }
/// Refuses native execution nested inside a host callback on the same thread.
struct Entered;
impl Entered {
    fn new() -> Result<Self> {
        if IN_RUNTIME.with(|active| active.replace(true)) {
            return Err(Error::Trap(
                "nested native execution is not supported".into(),
            ));
        }
        Ok(Self)
    }
}
impl Drop for Entered {
    fn drop(&mut self) {
        IN_RUNTIME.with(|active| active.set(false));
    }
}
/// One module inside WAMR, with its own bounded allocator pool.
struct Loaded {
    module: *mut c_void,
    runtime_bytes: u32,
}
// Not tied to a thread. `ModuleLease` allows one user at a time.
unsafe impl Send for Loaded {}
impl Loaded {
    fn new(bytes: &[u8], runtime_bytes: u32) -> Result<Self> {
        let len = u32::try_from(bytes.len()).map_err(|_| Error::MemoryExhausted)?;
        let module = unsafe { ce_load(bytes.as_ptr(), len, runtime_bytes) };
        if module.is_null() {
            return Err(Error::MemoryExhausted);
        }
        Ok(Self {
            module,
            runtime_bytes,
        })
    }
}
impl Drop for Loaded {
    fn drop(&mut self) {
        unsafe { ce_unload(self.module) }
    }
}
/// Admitted bytes and their native module, which is loaded by the first step and
/// kept until the last `Module` or instance is dropped. Every lease is independent:
/// steps of different leases run in parallel, steps of one lease take turns.
/// Waiting for a turn NEVER renews the deadline.
pub(super) struct ModuleLease {
    /// Private immutable admitted bytes; never exposed or mutated.
    pub(super) bytes: Box<[u8]>,
    native: Mutex<Option<Loaded>>,
}
impl ModuleLease {
    pub(super) fn new(bytes: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            bytes: bytes.into(),
            native: Mutex::new(None),
        })
    }
}
struct Native {
    ctx: *mut c_void,
}
impl Drop for Native {
    fn drop(&mut self) {
        unsafe { ce_destroy(self.ctx) }
    }
}
struct Watchdog {
    signal: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Watchdog {
    fn start(ctx: *mut c_void, deadline: Instant) -> std::io::Result<Self> {
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        let cloned = signal.clone();
        let address = ctx as usize;
        let thread = std::thread::Builder::new()
            .name("coglet-deadline".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                let (lock, cv) = &*cloned;
                let done = lock.lock().unwrap_or_else(|e| e.into_inner());
                let (done, _) = cv
                    .wait_timeout_while(
                        done,
                        deadline.saturating_duration_since(Instant::now()),
                        |v| !*v,
                    )
                    .unwrap_or_else(|e| e.into_inner());
                if !*done {
                    unsafe { ce_terminate(address as *mut c_void) };
                }
            })?;
        Ok(Self {
            signal,
            thread: Some(thread),
        })
    }
}
impl Drop for Watchdog {
    fn drop(&mut self) {
        let (lock, cv) = &*self.signal;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Native {
    /// The caller destroys the instance before it unloads `module`.
    fn new(module: &Loaded, limits: &Limits, import_policy: i32) -> Result<Self> {
        let ctx = unsafe {
            ce_create(
                module.module,
                limits.stack_bytes,
                limits.memory_pages,
                import_policy,
            )
        };
        if ctx.is_null() {
            return Err(Error::MemoryExhausted);
        }
        Ok(Self { ctx })
    }
    fn call(&mut self, name: &str, argc: u32, args: &mut [u32], deadline: Instant) -> Result<()> {
        if Instant::now() >= deadline {
            return Err(Error::DeadlineExceeded);
        }
        if unsafe { ce_remaining(self.ctx) } <= 0 {
            return Err(Error::ComputeExhausted);
        }
        let name = CString::new(name).map_err(|_| Error::InvalidArgument)?;
        let ok = unsafe { ce_call(self.ctx, name.as_ptr(), argc, args.as_mut_ptr()) };
        if Instant::now() >= deadline {
            return Err(Error::DeadlineExceeded);
        }
        if ok == 1 {
            return Ok(());
        }
        if unsafe { ce_remaining(self.ctx) } <= 0 {
            return Err(Error::ComputeExhausted);
        }
        // Caller-owned snapshot; the watchdog may write WAMR's exception until
        // it is joined, so never read the runtime's borrowed internal buffer.
        let mut message = [0 as c_char; 128];
        let copied = unsafe { ce_copy_exception(self.ctx, message.as_mut_ptr(), 128) };
        let text = if copied != 1 {
            "missing export".into()
        } else {
            unsafe { CStr::from_ptr(message.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        };
        if text == "Exception: wasm operand stack overflow"
            || text == "Exception: native stack overflow"
        {
            return Err(Error::MemoryExhausted);
        }
        Err(Error::Trap(text))
    }
}
/// Load and instantiate in a pool of its own, then drop both. No guest code runs
/// and the lease's cached module is neither used nor changed.
pub(super) fn preflight(lease: &ModuleLease, limits: &Limits, import_policy: i32) -> Result<()> {
    let module = Loaded::new(&lease.bytes, limits.runtime_bytes)?;
    // Declared AFTER `module`, so it is destroyed first.
    let _native = Native::new(&module, limits, import_policy)?;
    Ok(())
}
pub(super) fn execute<E>(
    lease: &ModuleLease,
    limits: Limits,
    input: StepInput,
    host: &mut dyn Host,
    import_policy: i32,
    enter: impl FnOnce() -> std::result::Result<(), E>,
) -> std::result::Result<StepOutcome, EntryError<E>> {
    if input.events.is_empty()
        || input.events.len() > u32::MAX as usize
        || input.events.len() as u64 > limits.host_bytes
    {
        return Err(EntryError::Setup(Error::InvalidArgument));
    }
    let _entered = Entered::new().map_err(EntryError::Setup)?;
    // A panic outside the caught host callback leaves native state unknown.
    let mut slot = lease
        .native
        .lock()
        .map_err(|_| EntryError::Setup(Error::UnqualifiedModule))?;
    if Instant::now() >= limits.deadline {
        return Err(EntryError::Setup(Error::DeadlineExceeded));
    }
    if slot
        .as_ref()
        .is_none_or(|m| m.runtime_bytes != limits.runtime_bytes)
    {
        // Unload BEFORE loading the replacement: one lease never holds two pools.
        *slot = None;
        *slot = Some(Loaded::new(&lease.bytes, limits.runtime_bytes).map_err(EntryError::Setup)?);
    }
    // Declared AFTER `slot`: the instance is destroyed before its module's turn ends.
    let created = Native::new(slot.as_ref().expect("loaded above"), &limits, import_policy);
    if created.is_err() {
        *slot = None;
    }
    let mut native = created.map_err(EntryError::Setup)?;
    let ctx = native.ctx;
    unsafe { ce_set_budget(ctx, limits.compute as i32) };
    let budget = StepBudget::new(limits.compute, limits.host_bytes, limits.deadline)
        .map_err(EntryError::Setup)?;
    let mut imports = ImportState {
        ctx,
        host,
        budget,
        last_remaining: limits.compute,
        error: None,
    };
    unsafe { ce_set_host(ctx, (&mut imports as *mut ImportState<'_>).cast()) };
    // Declared AFTER Native: cancellation and join run before every native drop,
    // including unwinding. The watchdog cannot race freed WAMR instance memory.
    let _watchdog = Watchdog::start(ctx, limits.deadline)
        .map_err(|_| EntryError::Setup(Error::MemoryExhausted))?;
    // Admission forbids automatic instantiation hooks. Select the first
    // explicit call before the fence, using abi_alloc when there is no initializer.
    let initializer = if unsafe { ce_has(ctx, c"_initialize".as_ptr()) } != 0 {
        Some("_initialize")
    } else if unsafe { ce_has(ctx, c"__wasm_call_ctors".as_ptr()) } != 0 {
        Some("__wasm_call_ctors")
    } else {
        None
    };
    imports
        .budget
        .before_guest_call()
        .map_err(EntryError::Setup)?;
    enter().map_err(EntryError::Refused)?;
    let result = (|| {
        if let Some(name) = initializer {
            native.call(name, 0, &mut [0], limits.deadline)?;
        }
        let mut args = [input.events.len() as u32];
        native.call("abi_alloc", 1, &mut args, limits.deadline)?;
        let ptr = args[0];
        imports
            .budget
            .charge_host_bytes(input.events.len() as u64)?;
        if unsafe { ce_write(ctx, ptr, input.events.as_ptr(), input.events.len() as u32) } == 0 {
            return Err(Error::InvalidPointer);
        }
        let mut args = [
            ptr,
            input.events.len() as u32,
            input.step as u32,
            (input.step >> 32) as u32,
            input.logical_time as u32,
            (input.logical_time >> 32) as u32,
            input.seed as u32,
            (input.seed >> 32) as u32,
        ];
        native.call("handle", 8, &mut args, limits.deadline)?;
        if args[0] != 0 {
            return Err(Error::GuestReturn(args[0]));
        }
        Ok(())
    })();
    let remaining = unsafe { ce_remaining(ctx) }.max(0) as u64;
    let compute_used =
        imports.budget.compute_used() + imports.last_remaining.saturating_sub(remaining);
    let result = if let Some(error) = imports.error.take() {
        Err(error)
    } else {
        result
    };
    Ok(StepOutcome {
        result,
        compute_used,
        host_bytes_used: imports.budget.host_bytes_used(),
    })
}
