//! Current enrolled-connection lifetime fence for trusted local consumers.
//! No readiness, SQL, Work or provider authority is conferred by this pin.
use super::*;
use coglet_llm::pool_http::{Control, Error as PoolError};
use std::sync::{
    MutexGuard, TryLockError, Weak,
    atomic::{AtomicBool, Ordering},
};

type Sessions = BTreeMap<String, (u64, Session)>;
type Lifetimes = BTreeMap<String, Arc<AtomicBool>>;

/// Wait out local contention, bounded by the caller's deadline and cancellation.
/// Poison still refuses at once.
fn lock_waiting<'a, T>(
    lock: &'a std::sync::Mutex<T>,
    control: &Control<'_>,
) -> coglet_llm::pool_http::Result<MutexGuard<'a, T>> {
    loop {
        control.check()?;
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(_)) => return Err(PoolError::Denied),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

/// Opaque reference to ONE enrolled connection in this Service instance.
///
/// Unlike `gateway_session`, this value can serialize an actual bounded local
/// operation with replacement/detach. It is not persistent or reconstructible,
/// and never follows reconnects. A newly created Service has a different registry.
/// The pin grants no permission to access private data or spend money.
/// ```compile_fail
/// use coglet_hub::operator::service::CurrentSession;
/// fn reconstruct() { let _ = CurrentSession {}; }
/// ```
pub struct CurrentSession {
    service: Weak<Service>,
    lifetime: Arc<AtomicBool>,
    peer: String,
    token: u64,
    local: iroh::EndpointId,
    binding: [u8; 32],
}

impl Service {
    /// Pin only the currently attached, live, enrolled Hub-role connection.
    /// This is trusted-local selection, not remote authentication. The existing
    /// connection handler owns attach/detach; callers cannot supply a binding.
    /// Contention refuses immediately rather than blocking a reactor or holding
    /// a sole-Store writer while waiting for another local lock.
    pub fn pin_gateway_session(self: &Arc<Self>, device: &str) -> Result<CurrentSession> {
        let sessions = self.sessions.try_lock().map_err(|_| Error::Denied)?;
        let lifetimes = self
            .session_lifetimes
            .try_lock()
            .map_err(|_| Error::Denied)?;
        self.pin_selected(device, &sessions, &lifetimes)
    }

    /// As `pin_gateway_session`, but wait out contention. Only for a dedicated
    /// blocking worker that holds no other lock and no Store writer.
    pub(crate) fn pin_gateway_session_waiting(
        self: &Arc<Self>,
        device: &str,
        control: &Control<'_>,
    ) -> coglet_llm::pool_http::Result<CurrentSession> {
        let sessions = lock_waiting(&self.sessions, control)?;
        let lifetimes = lock_waiting(&self.session_lifetimes, control)?;
        self.pin_selected(device, &sessions, &lifetimes)
            .map_err(|_| PoolError::Denied)
    }

    #[cfg(test)]
    pub(crate) fn while_sessions_held(&self, run: impl FnOnce()) {
        let _sessions = self.sessions.lock().unwrap();
        run();
    }

    fn pin_selected(
        self: &Arc<Self>,
        device: &str,
        sessions: &Sessions,
        lifetimes: &Lifetimes,
    ) -> Result<CurrentSession> {
        let (token, session) = sessions.get(device).ok_or(Error::Denied)?;
        if session.role() != coglet_proto::transport::Role::Hub
            || session.peer().to_string() != device
        {
            return Err(Error::Denied);
        }
        let binding = session.channel_binding().map_err(|_| Error::Denied)?;
        let lifetime = lifetimes.get(device).cloned().ok_or(Error::Denied)?;
        if !lifetime.load(Ordering::Acquire) {
            return Err(Error::Denied);
        }
        Ok(CurrentSession {
            service: Arc::downgrade(self),
            lifetime,
            peer: device.into(),
            token: *token,
            local: session.local(),
            binding,
        })
    }
}

impl CurrentSession {
    /// Execute ONE synchronous bounded callback while preventing local registry
    /// replacement/detach. Every invocation rechecks the current selected live
    /// connection and exact TLS binding, before AND after the callback.
    ///
    /// The intended provider owner acquires its sole-Store IMMEDIATE writer and
    /// performs full policy validation BEFORE calling this method. It must sample
    /// its fresh trusted clock inside the callback immediately before the syscall
    /// or receipt COMMIT. Control is checked after lock acquisition and callback.
    /// Do not run readiness RPCs, secret lookups, await, blocking I/O, acquire a
    /// Kernel State lock, or call attach/detach in the callback. No registry owner
    /// may acquire the Store writer while holding this lock (Store -> registry).
    ///
    /// Lock contention is a fail-closed refusal, not a new send/retry capability.
    /// A callback effect followed by a refusal is potentially effective: retain
    /// original uncertainty. Network connection closure cannot undo written TCP
    /// bytes. No check here replaces readiness/process or shared Authority gates.
    pub fn try_with_current<T>(
        &self,
        control: &Control<'_>,
        callback: impl FnOnce() -> coglet_llm::pool_http::Result<T>,
    ) -> coglet_llm::pool_http::Result<T> {
        self.try_with_selected(control, |_| callback())
    }

    /// Internal acquisition seam: the Session is selected under the same lifetime
    /// fence, never paired with a separately sampled gateway_session snapshot.
    /// The borrowed Session must not escape as an authority lease.
    pub(crate) fn try_with_selected<T>(
        &self,
        control: &Control<'_>,
        callback: impl FnOnce(&Session) -> coglet_llm::pool_http::Result<T>,
    ) -> coglet_llm::pool_http::Result<T> {
        control.check()?;
        let service = self.service.upgrade().ok_or(PoolError::Denied)?;
        let sessions = service.sessions.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock | TryLockError::Poisoned(_) => PoolError::Denied,
        })?;
        let lifetimes = service
            .session_lifetimes
            .try_lock()
            .map_err(|_| PoolError::Denied)?;
        self.with_registry(control, &sessions, &lifetimes, callback)
    }

    /// As `try_with_selected`, but wait out contention instead of refusing. A
    /// contended attempt never ran the callback, so waiting repeats no effect.
    /// Only for read-only acquisition on a dedicated blocking worker that holds
    /// no other lock and no Store writer; provider dispatch keeps the refusal.
    pub(crate) fn with_selected_waiting<T>(
        &self,
        control: &Control<'_>,
        callback: impl FnOnce(&Session) -> coglet_llm::pool_http::Result<T>,
    ) -> coglet_llm::pool_http::Result<T> {
        control.check()?;
        let service = self.service.upgrade().ok_or(PoolError::Denied)?;
        let sessions = lock_waiting(&service.sessions, control)?;
        let lifetimes = lock_waiting(&service.session_lifetimes, control)?;
        self.with_registry(control, &sessions, &lifetimes, callback)
    }

    fn with_registry<T>(
        &self,
        control: &Control<'_>,
        sessions: &Sessions,
        lifetimes: &Lifetimes,
        callback: impl FnOnce(&Session) -> coglet_llm::pool_http::Result<T>,
    ) -> coglet_llm::pool_http::Result<T> {
        let check = || {
            control.check()?;
            if !self.lifetime.load(Ordering::Acquire)
                || lifetimes
                    .get(&self.peer)
                    .is_none_or(|p| !Arc::ptr_eq(p, &self.lifetime))
            {
                return Err(PoolError::Denied);
            }
            let (token, session) = sessions.get(&self.peer).ok_or(PoolError::Denied)?;
            if *token != self.token
                || session.local() != self.local
                || session.peer().to_string() != self.peer
                || session.role() != coglet_proto::transport::Role::Hub
                || session.channel_binding().map_err(|_| PoolError::Denied)? != self.binding
            {
                return Err(PoolError::Denied);
            }
            Ok(())
        };
        check()?;
        let result = callback(&sessions.get(&self.peer).ok_or(PoolError::Denied)?.1)?;
        check()?;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "current_session_tests.rs"]
mod tests;
