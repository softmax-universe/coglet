//! Trusted-local SQL-before-WAL composition, not a guest or wire permission.
use crate::Result;
#[cfg(feature = "native-engine")]
use crate::RuntimeService;
#[cfg(feature = "native-engine")]
use std::sync::{Arc, Mutex};

/// Synchronous WAL callback borrowing the provider's SQL-free time recheck.
pub type RuntimeEntryApply<'a> = dyn FnMut(&dyn Fn() -> Result<()>) -> Result<()> + 'a;

/// A current exact-target authority provider, installed before native scheduling.
///
/// Acquire the existing Store/Authority SQL writer BEFORE invoking `apply` exactly
/// once. Keep it through `apply`, then release it before returning. `recheck` must
/// resample trusted time without SQL or locks; the runtime calls it after taking
/// WAL custody and immediately before a durable timer/entry write. Never execute
/// a guest, await, perform RPC, or reenter this provider from either callback.
/// This seam grants no private audience or product-specific policy by itself.
pub trait RuntimeEntryAuthority: Send + Sync {
    /// Explicit host policy; with_work_current must independently reauthorize it.
    fn work_llm_enabled(&self) -> bool {
        false
    }
    fn with_current(&self, target: &str, apply: &mut RuntimeEntryApply<'_>) -> Result<()>;
    /// Bounded expired pending-timer retirement, never renewed effect authority.
    /// Hosts must retain the exact original assigned request/Store witness.
    fn with_work_cleanup(
        &self,
        _target: &str,
        _assignment: &serde_json::Value,
        _local_deadline: u64,
        _apply: &mut RuntimeEntryApply<'_>,
    ) -> Result<()> {
        Err("permission_denied: Work cleanup authority required".into())
    }
    /// Original immutable assignment plus a separate executor-local cutoff.
    /// Default denial prevents a generic target grant from lending Work authority.
    fn with_work_current(
        &self,
        _target: &str,
        _assignment: &serde_json::Value,
        _local_deadline: u64,
        _apply: &mut RuntimeEntryApply<'_>,
    ) -> Result<()> {
        Err("permission_denied: current Work authority required".into())
    }
}

#[derive(Clone)]
#[cfg(feature = "native-engine")]
pub(crate) struct EntryAuthority {
    target: String,
    provider: Option<Arc<dyn RuntimeEntryAuthority>>,
    work: Option<(serde_json::Value, u64)>,
    cleanup: bool,
}
#[cfg(feature = "native-engine")]
impl EntryAuthority {
    pub(crate) fn is_bound(&self) -> bool {
        self.provider.is_some()
    }

    pub(crate) fn is_work(&self) -> bool {
        self.work.is_some()
    }
    pub(crate) fn capture(service: &Arc<Mutex<RuntimeService>>) -> Result<Self> {
        let locked = service.lock().map_err(|_| "runtime service poisoned")?;
        Ok(Self {
            target: locked.entry_target()?.into(),
            provider: locked.entry_authority.clone(),
            work: locked.current_work_entry()?,
            cleanup: locked.current_work_cleanup()?,
        })
    }

    pub(crate) fn with<T>(
        &self,
        apply: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
    ) -> Result<T> {
        let Some(provider) = &self.provider else {
            if self.work.is_some() {
                return Err("permission_denied: current Work authority required".into());
            }
            return apply(&|| Ok(()));
        };
        let mut apply = Some(apply);
        let mut result = None;
        let mut callback = |recheck: &dyn Fn() -> Result<()>| {
            let call = apply.take().ok_or("authority callback repeated")?;
            result = Some(call(recheck)?);
            Ok(())
        };
        if let Some((event, deadline)) = &self.work {
            if self.cleanup {
                provider.with_work_cleanup(&self.target, event, *deadline, &mut callback)?;
            } else {
                provider.with_work_current(&self.target, event, *deadline, &mut callback)?;
            }
        } else {
            provider.with_current(&self.target, &mut callback)?;
        }
        result.ok_or_else(|| "authority callback missing".into())
    }

    pub(crate) fn check_target(&self, service: &RuntimeService) -> Result<()> {
        let same_provider = match (&self.provider, &service.entry_authority) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if service.entry_target()? != self.target
            || !same_provider
            || service.current_work_entry()? != self.work
            || service.current_work_cleanup()? != self.cleanup
        {
            return Err("permission_denied".into());
        }
        Ok(())
    }
}

#[cfg(feature = "native-engine")]
impl RuntimeService {
    /// Bind the native timer-retention and actual-entry boundaries to an existing
    /// authority owner. One-way, trusted startup configuration; not WAL state.
    /// Rebind on every reopen BEFORE enabling native scheduling. No fallback or
    /// replacement is allowed after binding, even when the provider refuses.
    pub fn bind_entry_authority(&mut self, provider: Arc<dyn RuntimeEntryAuthority>) -> Result<()> {
        if !self.can_bind_entry_authority() {
            return Err("entry authority must be bound once before native scheduling".into());
        }
        self.entry_authority = Some(provider);
        Ok(())
    }

    /// Retain due timers under current authority without running a guest. Call
    /// without holding the service or Store mutex. Native pumps use the same
    /// boundary automatically, including their internal due-timer retention.
    pub fn queue_due_timers_current(service: &Arc<Mutex<Self>>, now: u64) -> Result<()> {
        let authority = EntryAuthority::capture(service)?;
        authority.with(|recheck| {
            let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
            authority.check_target(&locked)?;
            recheck()?;
            locked.queue_due_timers_inner(now, recheck)
        })
    }
}
