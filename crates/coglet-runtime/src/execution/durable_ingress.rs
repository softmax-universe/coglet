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

    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn retains_surface_grant(&self, surface: &str, epoch: u64) -> bool {
        Self::retains(&self.state, surface, epoch)
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn retain_surface_grant(
        &mut self,
        surface: &str,
        epoch: u64,
        expires: u64,
        grant: Value,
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

    /// Committed before the queue is purged: a crash between the two leaves
    /// events that restart then discards.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn drop_retained_grant(&mut self, surface: &str, epoch: u64) -> Result<()> {
        if !Self::retains(&self.state, surface, epoch) {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.retained_grants.remove(surface);
        self.commit_dispatch(next)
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
                && r["events"]
                    .as_array()
                    .is_some_and(|es| es.contains(&event))
        }) {
            PrivateIngressState::Committed
        } else {
            PrivateIngressState::Dropped
        };
        Some((event, state))
    }

    #[cfg(feature = "private-ownership-foundation")]
    /// One guest-derived file, only if every private source it can depend on is
    /// currently exportable to `actor`. `None` if the file does not exist. The
    /// caller also holds the export permit of what it discloses.
    pub fn private_derived_read(&self, actor: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let Some(file) = self.receiver_snapshot().files.files().get(path) else {
            return Ok(None);
        };
        self.private_read_gate(actor, path)?;
        hex::decode(file).map(Some).map_err(|e| e.to_string())
    }
}
