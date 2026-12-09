//! Additive trusted-host instance API; no shared guest, binding or WAL slots.
use super::*;

/// Opaque owned runtime instance. Serialize calls on this handle and its links.
/// Distinct instances may coexist; the native engine may serialize execution.
/// Neither invalid pointers nor aborts/signals are contained by this API.
pub struct CogletRuntimeInstance {
    state: Arc<InstanceState>,
}

pub(super) struct InstanceState {
    binding: SurfaceBinding,
    runtime: Mutex<Option<Arc<Mutex<crate::RuntimeService>>>>,
    pub(super) fenced: AtomicBool,
    pub(super) generation: AtomicU64,
    failed_at_start: AtomicU64,
}

impl InstanceState {
    fn stop(&self) -> i32 {
        // Only discard poisoned service state; never execute or unpoison it.
        let mut runtime = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        *runtime = None;
        self.runtime.clear_poison();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.fenced.store(false, Ordering::SeqCst);
        0
    }
}

/// Create an independent stopped instance with immutable trusted binding JSON.
/// Returns 0 on success, -1 for invalid inputs, -2 for a caught panic.
/// Clears non-null `out` before validation; does not configure the legacy API.
/// # Safety
/// `config` references `n` readable immutable bytes. `out` is null or writable,
/// aligned storage for one instance pointer, not aliased with `config`.
pub unsafe extern "C" fn coglet_runtime_instance_create(
    config: *const u8,
    n: usize,
    out: *mut *mut CogletRuntimeInstance,
) -> i32 {
    // No existing execution state can become uncertain during creation.
    let fence = AtomicBool::new(false);
    guarded_with(&fence, || {
        if out.is_null() {
            return -1;
        }
        unsafe { out.write(ptr::null_mut()) };
        if config.is_null() || n == 0 || n > SURFACE_MAX_FRAME {
            return -1;
        }
        let Ok(binding) = SurfaceBinding::from_config(unsafe { slice::from_raw_parts(config, n) })
        else {
            return -1;
        };
        let instance = Box::new(CogletRuntimeInstance {
            state: Arc::new(InstanceState {
                binding,
                runtime: Mutex::new(None),
                fenced: AtomicBool::new(false),
                generation: AtomicU64::new(0),
                failed_at_start: AtomicU64::new(0),
            }),
        });
        unsafe { out.write(Box::into_raw(instance)) };
        0
    })
}

/// Start/recover this instance using the same trusted JSON as runtime_start.
/// Returns 0 started, -1 invalid/already started, -2 startup failure or fenced.
/// # Safety
/// `instance` is null or live and exclusively held along with its links.
/// `config` references `n` readable immutable bytes for this call.
pub unsafe extern "C" fn coglet_runtime_instance_start(
    instance: *mut CogletRuntimeInstance,
    config: *const u8,
    n: usize,
) -> i32 {
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return -1;
    };
    let state = &instance.state;
    guarded_with(&state.fenced, || {
        if state.fenced.load(Ordering::SeqCst) {
            return -2;
        }
        unsafe { start_service(config, n, &state.runtime, &state.failed_at_start) }
    })
}

/// Status: 0 running, 1 stopped, -1 null, -2 guest failure or caught panic.
/// # Safety
/// `instance` is null or a live handle with serialized access.
pub unsafe extern "C" fn coglet_runtime_instance_status(
    instance: *mut CogletRuntimeInstance,
) -> i32 {
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return -1;
    };
    let state = &instance.state;
    guarded_with(&state.fenced, || {
        if state.fenced.load(Ordering::SeqCst) {
            return -2;
        }
        let Ok(runtime) = state.runtime.lock() else {
            return -2;
        };
        let Some(service) = runtime.as_ref() else {
            return 1;
        };
        let Ok(service) = service.lock() else {
            return -2;
        };
        if service.failed_attempts() as u64 > state.failed_at_start.load(Ordering::SeqCst) {
            -2
        } else {
            0
        }
    })
}

/// Stop only after every link owned by this instance closes (including links
/// opened while stopped). Returns 1 with live links, -1 for null, otherwise 0.
/// Only this owner's fence is cleared, after dropping its uncertain service.
/// # Safety
/// `instance` is null or live, exclusively held along with its links.
pub unsafe extern "C" fn coglet_runtime_instance_stop(instance: *mut CogletRuntimeInstance) -> i32 {
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return -1;
    };
    let state = &instance.state;
    guarded_with(&state.fenced, || {
        if Arc::strong_count(state) != 1 {
            return 1;
        }
        state.stop()
    })
}

/// Stop and free an instance. Null is a successful no-op. Returns 1 with live
/// links (handle remains valid), -2 on a caught panic (handle remains valid).
/// # Safety
/// Non-null `instance` is live and exclusively held along with its links.
/// After a 0 return it must never be used again, including a second destroy.
pub unsafe extern "C" fn coglet_runtime_instance_destroy(
    instance: *mut CogletRuntimeInstance,
) -> i32 {
    if instance.is_null() {
        return 0;
    }
    let status = unsafe { coglet_runtime_instance_stop(instance) };
    if status != 0 {
        return status;
    }
    // stop already dropped all potentially uncertain service state.
    let fence = AtomicBool::new(false);
    guarded_with(&fence, || {
        unsafe { drop(Box::from_raw(instance)) };
        0
    })
}

/// Open a link routed exclusively to this owner's binding/service. Existing
/// send/recv/close accept the returned handle without any global selection.
/// # Safety
/// `instance` is null or live, exclusively held with its links. `out` is null or
/// writable aligned storage for one link pointer, not aliased with the instance.
pub unsafe extern "C" fn coglet_surface_open_instance(
    instance: *mut CogletRuntimeInstance,
    abi_version: u32,
    out: *mut *mut CogletSurfaceLink,
) -> i32 {
    if out.is_null() {
        return -1;
    }
    unsafe { out.write(ptr::null_mut()) };
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return -1;
    };
    let state = &instance.state;
    guarded_with(&state.fenced, || {
        if state.fenced.load(Ordering::SeqCst) {
            return -2;
        }
        if abi_version != 1 {
            return -1;
        }
        let Ok(runtime) = state.runtime.lock() else {
            return -2;
        };
        let session = if let Some(service) = &*runtime {
            match SurfaceSession::with_service(state.binding.clone(), service.clone()) {
                Ok(session) => session,
                Err(_) => return -2,
            }
        } else {
            SurfaceSession::new(state.binding.clone())
        };
        let link = Box::new(CogletSurfaceLink {
            session,
            owner: Some(state.clone()),
            clock: Instant::now(),
            generation: state.generation.load(Ordering::SeqCst),
            timings: timing::History::default(),
            #[cfg(all(test, feature = "native-engine"))]
            before_copy: None,
            #[cfg(all(test, feature = "native-engine"))]
            after_copy: None,
            #[cfg(feature = "ffi-test-hooks")]
            recv_pump_hold: None,
        });
        unsafe { out.write(Box::into_raw(link)) };
        0
    })
}

/// TEST BUILDS ONLY: inject a caught panic with this owner's service locks held.
/// # Safety
/// `instance` is null or live and exclusively held with its links.
#[cfg(feature = "ffi-test-hooks")]
pub unsafe extern "C" fn coglet_runtime_instance_test_panic(
    instance: *mut CogletRuntimeInstance,
) -> i32 {
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return -1;
    };
    let state = &instance.state;
    guarded_with(&state.fenced, || {
        let runtime = state.runtime.lock().unwrap();
        let _service = runtime.as_ref().map(|s| s.lock().unwrap());
        panic!("injected recoverable instance FFI panic");
    })
}
