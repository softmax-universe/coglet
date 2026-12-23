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

impl RuntimeService {
    /// PROTOTYPE: explicit restart across a boot change. The true downtime is
    /// unknowable, so assume the worst: move past every persisted horizon.
    pub fn fence_changed_boot_for_local_restart(&mut self) -> Result<bool> {
        if self.state.managed.is_some() || self.state.browser_custody.contained {
            return Err("local reboot recovery requires an unmanaged app runtime".into());
        }
        if !self.store.is_healthy() || self.state.runtime.unresolved_attempt.is_some() {
            return Err("local reboot recovery requires a reconciled runtime".into());
        }
        let mut next = self.state.clone();
        let mut horizon = next.runtime.time;
        for saved in next.dispatches.values() {
            horizon = horizon.max(saved.retained_until());
        }
        for (values, key) in [
            (&next.runtime.pending_actions, "deadline"),
            (&next.runtime.pending_timers, "at"),
        ] {
            for value in values.values() {
                horizon = horizon.max(value[key].as_u64().ok_or("missing persisted horizon")?);
            }
        }
        let Some(anchor) = self.fenced_boot_anchor(horizon)? else {
            return Ok(false);
        };
        next.clock_anchor = Some(anchor);
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "retention_restart_tests.rs"]
mod tests;
