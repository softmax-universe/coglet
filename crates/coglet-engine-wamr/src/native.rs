use super::EntryError;
use coglet_engine::{Error, GuestMemory, Host, Limits, Result, StepBudget, StepInput, StepOutcome};
use std::cell::{Cell, RefCell};
#[cfg(all(test, feature = "interpreter"))]
#[path = "owner_tests.rs"]
mod owner_tests;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};
unsafe extern "C" {
    fn ce_create(
        lease_id: u64,
        bytes: *const u8,
        len: u32,
        pool: u32,
        stack: u32,
        pages: u32,
        import_policy: i32,
    ) -> *mut c_void;
    fn ce_call(ctx: *mut c_void, name: *const c_char, argc: u32, argv: *mut u32) -> i32;
    fn ce_has(ctx: *mut c_void, name: *const c_char) -> i32;
    fn ce_set_budget(ctx: *mut c_void, budget: i32);
    fn ce_remaining(ctx: *mut c_void) -> i32;
    fn ce_terminate(ctx: *mut c_void);
    fn ce_copy_exception(ctx: *mut c_void, output: *mut c_char, capacity: u32) -> i32;
    fn ce_write(ctx: *mut c_void, ptr: u32, bytes: *const u8, len: u32) -> i32;
    fn ce_destroy(ctx: *mut c_void);
    fn ce_release_owner(lease_id: u64);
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
// WAMR runtime init/allocator/native registry are process-global. Serialize the
// entire native lifetime; no pointer escapes. Waiting NEVER renews the deadline.
static RUNTIME: Mutex<Option<OwnerLease>> = Mutex::new(None);
static NEXT_LEASE: AtomicU64 = AtomicU64::new(1);
thread_local! { static IN_RUNTIME: Cell<bool> = const { Cell::new(false) }; }
pub(super) struct ModuleLease {
    id: u64,
}
impl ModuleLease {
    pub(super) fn new() -> Result<Arc<Self>> {
        let mut id = NEXT_LEASE.load(Ordering::Relaxed);
        loop {
            let next = id.checked_add(1).ok_or(Error::UnqualifiedModule)?;
            match NEXT_LEASE.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(current) => id = current,
            }
        }
        Ok(Arc::new(Self { id }))
    }
}
impl Drop for ModuleLease {
    fn drop(&mut self) {
        try_reclaim();
    }
}
struct OwnerLease {
    id: u64,
    lease: Weak<ModuleLease>,
}
fn reclaim(owner: &mut Option<OwnerLease>) {
    // Never upgrade: dropping a temporary strong lease here could recurse into
    // reclamation. The mutex prevents replacing or using this native owner.
    if owner.as_ref().is_some_and(|o| o.lease.strong_count() == 0) {
        let stale = owner.take().expect("stale owner");
        unsafe { ce_release_owner(stale.id) };
    }
}
fn try_reclaim() {
    loop {
        let lock = match RUNTIME.try_lock() {
            Ok(lock) => lock,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        // Even a nonblocking cleanup attempt can race ANOTHER lease's final
        // drop. It must use the same unlock protocol as an execution guard.
        if !unlock_and_check(lock, false) {
            return;
        }
    }
}
fn unlock_and_check(mut lock: MutexGuard<'static, Option<OwnerLease>>, test_hooks: bool) -> bool {
    #[cfg(not(all(test, feature = "interpreter")))]
    let _ = test_hooks;
    #[cfg(all(test, feature = "interpreter"))]
    owner_tests::exit_hook(if test_hooks { 0 } else { 3 });
    reclaim(&mut lock);
    // A weak snapshot is safe outside the lock; never retain a strong lease.
    let pending = lock.as_ref().map(|o| o.lease.clone());
    #[cfg(all(test, feature = "interpreter"))]
    owner_tests::exit_hook(if test_hooks { 1 } else { 4 });
    drop(lock);
    #[cfg(all(test, feature = "interpreter"))]
    owner_tests::exit_hook(if test_hooks { 2 } else { 5 });
    // Checking BEFORE unlock would leave a hole. After this check a final drop
    // can acquire the idle lock, or a new holder repeats this exact protocol.
    pending.is_some_and(|lease| lease.strong_count() == 0)
}
struct RuntimeGuard {
    lock: Option<MutexGuard<'static, Option<OwnerLease>>>,
}
impl RuntimeGuard {
    fn enter() -> Result<Self> {
        if IN_RUNTIME.with(|active| active.replace(true)) {
            return Err(Error::Trap(
                "nested native execution is not supported".into(),
            ));
        }
        let (lock, poisoned) = match RUNTIME.lock() {
            Ok(lock) => (lock, false),
            Err(e) => (e.into_inner(), true),
        };
        let mut guard = Self { lock: Some(lock) };
        reclaim(guard.lock.as_mut().expect("runtime lock"));
        if poisoned {
            return Err(Error::UnqualifiedModule);
        }
        Ok(guard)
    }
    fn set_owner(&mut self, lease: &Arc<ModuleLease>) {
        **self.lock.as_mut().expect("runtime lock") = Some(OwnerLease {
            id: lease.id,
            lease: Arc::downgrade(lease),
        });
    }
}
impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        // Close the final-drop race between the locked cleanup and unlock.
        // If another guard wins this attempt, its exit performs the same sweep.
        // Otherwise a later final drop can acquire the now-idle mutex itself.
        if unlock_and_check(self.lock.take().expect("runtime lock"), true) {
            try_reclaim();
        }
        IN_RUNTIME.with(|active| active.set(false));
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
pub(super) fn execute<E>(
    lease: &Arc<ModuleLease>,
    bytes: &[u8],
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
    let mut guard = RuntimeGuard::enter().map_err(EntryError::Setup)?;
    if Instant::now() >= limits.deadline {
        return Err(EntryError::Setup(Error::DeadlineExceeded));
    }
    let ctx = unsafe {
        ce_create(
            lease.id,
            bytes.as_ptr(),
            bytes.len() as u32,
            limits.runtime_bytes,
            limits.stack_bytes,
            limits.memory_pages,
            import_policy,
        )
    };
    if ctx.is_null() {
        return Err(EntryError::Setup(Error::MemoryExhausted));
    }
    guard.set_owner(lease);
    let mut native = Native { ctx };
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
