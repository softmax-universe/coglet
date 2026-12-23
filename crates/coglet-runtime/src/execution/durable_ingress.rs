//! ADR-0058: queued private ingress that outlives its session and the process.
//!
//! A trusted in-process host retains one source's grant in the WAL. While the
//! source still has that grant epoch, disconnect and restart keep its queued
//! events, and a new session resumes the same epoch and expiry. A newer epoch,
//! kill, expiry and an ownership change discard them as before.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "private-ownership-foundation"), allow(dead_code))]
pub(super) struct RetainedGrant {
    epoch: u64,
    /// Runtime logical time. Resuming never moves it.
    expires: u64,
    grant: Value,
    /// Whom the host admits for. Recovery under anyone else discards.
    holder: String,
}

/// What the WAL shows about one admitted private event.
#[cfg(feature = "private-ownership-foundation")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateIngressState {
    /// Still queued, so no step has committed it.
    Queued,
    /// A committed step consumed it.
    Committed,
    /// Neither queued nor committed: discarded, or its step aborted.
    Dropped,
}

impl RuntimeService {
    pub(super) fn retains(state: &ServiceState, surface: &str, epoch: u64) -> bool {
        state
            .retained_grants
            .get(surface)
            .is_some_and(|r| r.epoch == epoch)
    }

    /// A session ended: its authority is torn down as always. Only the queue
    /// of a retained grant, and the grant row, outlive it.
    pub(crate) fn disconnect_surface_events(&mut self, surface: &str, epoch: u64) {
        let keep = cfg!(feature = "private-ownership-foundation");
        let _ = self.teardown_surface_events(surface, epoch, keep);
    }

    /// A kill is acknowledged only once no restart can resume the grant.
    pub(crate) fn kill_surface_events(&mut self, surface: &str, epoch: u64) -> Result<()> {
        let retained = Self::retains(&self.state, surface, epoch);
        self.purge_surface_events(surface, epoch)?;
        // Recovery only holds the purge in memory: the peer retries the kill.
        if retained && Self::retains(&self.state, surface, epoch) {
            return Err(crate::surface::OBSERVATION_BACKPRESSURE.into());
        }
        Ok(())
    }

    /// State without any retained grant or what it kept.
    pub(super) fn without_retained_grants(state: &ServiceState) -> Result<ServiceState> {
        let mut next = state.clone();
        for (source, r) in &state.retained_grants {
            if let Some(purged) = Self::purged_surface_state(&next, source, r.epoch, false)? {
                next = purged;
            }
        }
        Ok(next)
    }

    /// Discard every retained grant, and what it kept, except the one for
    /// `keep`'s `(source, holder)`.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn revoke_retained_grants(&mut self, keep: Option<(&str, &str)>) -> Result<()> {
        let stale: Vec<_> = self
            .state
            .retained_grants
            .iter()
            .filter(|(source, r)| keep != Some((source.as_str(), r.holder.as_str())))
            .map(|(source, r)| (source.clone(), r.epoch))
            .collect();
        for (source, epoch) in stale {
            self.kill_surface_events(&source, epoch)?;
        }
        Ok(())
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn retain_surface_grant(
        &mut self,
        surface: &str,
        epoch: u64,
        expires: u64,
        grant: Value,
        holder: &str,
    ) -> Result<()> {
        if epoch == 0
            || self.surface_epoch(surface) != epoch
            || !self.state.private_bindings.contains_key(surface)
        {
            return Err("permission_denied".into());
        }
        let mut next = self.state.clone();
        next.retained_grants.insert(
            surface.to_owned(),
            RetainedGrant {
                epoch,
                expires,
                grant,
                holder: holder.to_owned(),
            },
        );
        self.commit_dispatch(next)
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn retained_surface_grant(&self, surface: &str, epoch: u64) -> Option<(u64, Value)> {
        self.state
            .retained_grants
            .get(surface)
            .filter(|r| r.epoch == epoch && self.surface_epoch(surface) == epoch)
            .map(|r| (r.expires, r.grant.clone()))
    }

    /// Whether `source` ever admitted a `kind` event with this
    /// `payload.request_id`.
    #[cfg(feature = "private-ownership-foundation")]
    pub fn private_ingress_admitted(&self, source: &str, kind: &str, request_id: &str) -> bool {
        self.state.private_ingress_receipts.values().any(|r| {
            r.source == source
                && r.event["kind"] == kind
                && r.event["payload"]["request_id"] == request_id
        })
    }

    #[cfg(feature = "private-ownership-foundation")]
    /// The newest event of `kind` that `source` admitted with this
    /// `payload.request_id`. Custody only: the caller applies disclosure policy.
    pub fn private_ingress_outcome(
        &self,
        source: &str,
        kind: &str,
        request_id: &str,
    ) -> Option<(Value, PrivateIngressState)> {
        let event = self
            .state
            .private_ingress_receipts
            .values()
            .filter(|r| {
                r.source == source
                    && r.event["kind"] == kind
                    && r.event["payload"]["request_id"] == request_id
            })
            .max_by_key(|r| r.event["seq"].as_u64())?
            .event
            .clone();
        let state = if self.state.router.events().any(|e| *e == event) {
            PrivateIngressState::Queued
        } else if self.store.record_heads().iter().any(|r| {
            r["status"] == "committed"
                && r["events"].as_array().is_some_and(|es| es.contains(&event))
        }) {
            PrivateIngressState::Committed
        } else {
            PrivateIngressState::Dropped
        };
        Some((event, state))
    }

    #[cfg(feature = "private-ownership-foundation")]
    /// One conversation reply file, only if every private source it can depend
    /// on is currently exportable to `actor`. `None` if the file does not
    /// exist: existence is visible before the gate, so no other path is read.
    /// The caller also holds the export permit of what it discloses.
    pub fn private_derived_read(&self, actor: &str, path: &str) -> Result<Option<Vec<u8>>> {
        if !path.starts_with("/data/conversation/replies/") {
            return Err("permission_denied".into());
        }
        let Some(file) = self.receiver_snapshot().files.files().get(path) else {
            return Ok(None);
        };
        self.private_read_gate(actor, path)?;
        hex::decode(file).map(Some).map_err(|e| e.to_string())
    }
}
