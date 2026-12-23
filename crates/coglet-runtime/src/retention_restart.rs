//! Explicit native restart fence for retained, uncertain adapter effects.
use super::*;

impl RuntimeService {
    /// Native supervisor operation, before exposing any listener/scheduler.
    /// This is NOT a recovery RPC or a claim that an adapter effect completed.
    /// The app explicitly requests this on every supervised startup while holding
    /// its existing host.lock; this service owns the exclusive WAL lock. Managed
    /// and browser work have separate stop/authority boundaries and are deliberately
    /// not handled here.
    pub fn retire_expired_dispatches_for_local_restart(&mut self) -> Result<usize> {
        if self.state.managed.is_some() || self.state.browser_custody.contained {
            return Err("local retention restart requires an unmanaged app runtime".into());
        }
        // A staged receipt is durable history, not an unresolved guest attempt.
        // commit_dispatch updates that staged frame while preserving its receipt.
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("local retention restart requires attempt reconciliation".into());
        }
        if self.state.dispatches.is_empty() {
            return Ok(0);
        }
        // Read ONLY the already established native epoch. Missing anchors, reboot,
        // rollback and unhealthy storage fail closed; no caller-supplied clock.
        let (now, _) = self.supervised_clock_mapping()?;
        let mut next = self.state.clone();
        let mut count = 0;
        for saved in next.dispatches.values_mut() {
            if saved.stopped || saved.terminal_at.is_some() {
                continue;
            }
            if now < saved.prepared_at {
                return Err("local retention restart clock precedes prepared dispatch".into());
            }
            if now < saved.retained_until() {
                continue;
            }
            if saved.browser_work.is_some() || saved.browser_origin.is_some() {
                return Err("local retention restart cannot retire browser work".into());
            }
            // Stop retransmission only. Preserve exact intent/envelope, admission,
            // unknown completion, pending action, and all historical receipts.
            // The timestamp in the same append-only WAL frame audits this fence.
            saved.stopped = true;
            saved.retention_retired_at = Some(now);
            count += 1;
        }
        if count != 0 {
            self.commit_dispatch(next)?;
        }
        Ok(count)
    }
}

/// Minimum jump past the last committed boundary: the longest adapter grant and
/// the surface protocol's minimum deduplication retention.
const REBOOT_FLOOR_US: u64 = 86_400_000_000;

impl RuntimeService {
    /// Local app startup only (ADR-0070), before listeners or guest execution.
    /// Downtime across a boot change is unknowable, so never estimate it: anchor
    /// the new boot past every retained horizon. Nothing old can be live again,
    /// nothing is deleted, and unknown outcomes stay unknown. The same boot is a
    /// no-op; callers then retire expired dispatches as on any other startup.
    pub fn fence_changed_boot_for_local_restart(&mut self) -> Result<bool> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        if !self.clock_boot_changed()? {
            return Ok(false);
        }
        if self.state.managed.is_some()
            || self.state.browser_custody.contained
            || self.state.mail_router.is_some()
            || self.state.dispatches.values().any(|saved| {
                !saved.stopped
                    && saved.terminal_at.is_none()
                    && (saved.browser_work.is_some() || saved.browser_origin.is_some())
            })
        {
            return Err("local reboot recovery requires an unmanaged app runtime".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("local reboot recovery requires attempt reconciliation".into());
        }
        let horizon = self.retained_horizon()?;
        let mut next = self.state.clone();
        next.clock_anchor = Some(self.fenced_boot_anchor(horizon)?);
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(true)
    }

    /// Latest runtime-epoch instant at which any retained state could be live.
    fn retained_horizon(&self) -> Result<u64> {
        let state = &self.state;
        let mut committed = state.runtime.time;
        let mut horizon = 0;
        for runtime in
            std::iter::once(&state.runtime).chain(state.staged_boundary.iter().map(|s| &s.runtime))
        {
            committed = committed.max(runtime.time);
            for (values, key) in [
                (&runtime.pending_actions, "deadline"),
                (&runtime.pending_timers, "at"),
            ] {
                for value in values.values() {
                    horizon = horizon.max(value[key].as_u64().ok_or("missing retained horizon")?);
                }
            }
            for pending in runtime.reads.pending.values() {
                horizon = horizon
                    .max(pending.source.expires)
                    .max(pending.request()?.deadline);
            }
        }
        for saved in state.dispatches.values() {
            committed = committed.max(saved.prepared_at);
            horizon = horizon.max(saved.retained_until());
        }
        for lease in state.private_events.values() {
            horizon = horizon.max(lease.expires());
        }
        for heard in state.heard_pending.values() {
            horizon = horizon.max(heard.expires);
        }
        Ok(horizon.max(
            committed
                .checked_add(REBOOT_FLOOR_US)
                .ok_or("runtime clock overflow")?,
        ))
    }
}

#[cfg(test)]
#[path = "retention_restart_tests.rs"]
mod tests;
