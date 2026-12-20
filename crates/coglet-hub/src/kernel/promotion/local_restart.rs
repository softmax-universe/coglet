//! Trusted-local Optimizer host process orchestration, NOT a router wire service.
//!
//! The embedding authenticates its operator, provisions a protected foreground
//! command/socket pair and gives this owner exclusive custody of a SINGLE-target
//! daemon. Same-UID hostile code and daemonizing/shell wrappers are unsupported.
//! No PID from a request is accepted. InstalledPatchBasis remains in-process only;
//! this module neither transports it nor grants Factory/build/patch authority.
use super::{
    local_applied::{AppliedAttestation, AppliedClient},
    local_emergency::{self, EmergencyClient, RevokeDurability, RevokedLease, StopReconciliation},
    local_health::{AttemptFence, HealthClient, Lifecycle, OutputLeaseState},
};
use crate::{Error, Result};
use coglet_proto::transport::{Role, Session};
use serde::Deserialize;
use serde_json::json;
use std::process::{Child, Command, ExitStatus};
use std::sync::Arc;
use tokio::sync::Semaphore;

struct Handoff {
    applied: AppliedClient,
    device: iroh::EndpointId,
    original: AppliedAttestation,
    stop: EmergencyClient,
    start_id: Option<String>,
    future_stop: Option<EmergencyClient>,
    recovered: Option<AppliedAttestation>,
}

/// A non-cloneable owner, not a restart loop. Errors never spawn another daemon,
/// reset a gate, clear an attempt fence, replace an operation ID or retry a guest.
/// Drop retires only its own child (kill AND reap), including on failed readiness.
/// All-target containment is deliberately not inferred from one target's gate.
/// Use only for an exclusively managed single-target daemon.
pub struct ManagedDaemon {
    child: Option<Child>,
    handoff: Option<Handoff>,
    replaced: bool,
}
impl ManagedDaemon {
    pub fn spawn(command: &mut Command) -> Result<Self> {
        Ok(Self {
            child: Some(command.spawn().map_err(|_| Error::Unavailable)?),
            handoff: None,
            replaced: false,
        })
    }

    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>> {
        self.child
            .as_mut()
            .ok_or(Error::Denied)?
            .try_wait()
            .map_err(|_| Error::Unavailable)
    }

    /// A fresh authenticated revoke/drain precedes process retirement. A clear
    /// sample is observational, not a promise that a guest cannot enter before
    /// kill: the replacement must independently refuse unresolved attempts.
    /// Cancellation before retirement leaves the original child owned and fenced.
    /// Once replacement is attempted, even spawn failure forbids another attempt.
    pub async fn retire_for_restart(
        &mut self,
        applied: AppliedClient,
        device: iroh::EndpointId,
        stop: EmergencyClient,
    ) -> Result<()> {
        if self.handoff.is_some()
            || self.replaced
            || self.child.is_none()
            || !same_scope(&applied, &stop)
        {
            return Err(Error::Denied);
        }
        let original = applied.attest().await.map_err(|_| Error::Denied)?;
        let sample = HealthClient::new(&original)
            .observe()
            .await
            .map_err(|_| Error::Denied)?;
        if sample.result().attempt_fence != AttemptFence::Clear {
            return Err(Error::Denied);
        }
        let revoked = stop.revoke().await.map_err(|_| Error::Denied)?;
        if revoked.daemon_instance() != original.daemon_instance()
            || revoked.lease() != RevokedLease::Revoked
            || !revoked.in_flight_drained()
            || !matches!(
                revoked.durability(),
                RevokeDurability::Recorded | RevokeDurability::NotRequired
            )
        {
            return Err(Error::Denied);
        }
        self.handoff = Some(Handoff {
            applied,
            device,
            original,
            stop,
            start_id: None,
            future_stop: None,
            recovered: None,
        });
        self.reap()
    }

    /// Launch once after retirement. The embedding may inspect/reopen custody
    /// before this call, but must release ALL old WAL owners before launch.
    /// Spawn success is not readiness, and readiness failure never authorizes a
    /// second launch. The owner retains the replacement even if recovery fails.
    pub fn launch_replacement(&mut self, command: &mut Command) -> Result<()> {
        if self.handoff.is_none() || self.replaced || self.child.is_some() {
            return Err(Error::Denied);
        }
        self.replaced = true;
        self.child = Some(command.spawn().map_err(|_| Error::Unavailable)?);
        Ok(())
    }

    /// Resume through existing authenticated producer and lifecycle methods.
    /// The ORIGINAL stop must reconcile, then the ORIGINAL fresh start ID is
    /// retained across errors. A future collision-free stop is provisioned by the
    /// operator, never generated or installed as a side effect of this utility.
    /// No readiness retries or deadline extensions occur here. Failure/uncertain
    /// enable requires explicit reconciliation, not a second restart-to-green.
    pub async fn recover_closed(
        &mut self,
        session: &Session,
        future_stop: &EmergencyClient,
        start_id: &str,
    ) -> Result<AppliedAttestation> {
        let h = self.handoff.as_mut().ok_or(Error::Denied)?;
        let old = h.stop.binding();
        let new = future_stop.binding();
        if self.child.is_none()
            || !self.replaced
            || !same_scope(&h.applied, future_stop)
            || !local_emergency::hex(start_id, 32)
            || old.stop_operation_id == new.stop_operation_id
            || start_id == old.stop_operation_id
            || start_id == new.stop_operation_id
            || session.peer() != h.device
            || session.role() != Role::Hub
            || session.selected_version().is_none()
            || session.local().to_string() != h.applied.binding().router
            || h.start_id.as_deref().is_some_and(|id| id != start_id)
            || h.future_stop
                .as_ref()
                .is_some_and(|s| s.binding().stop_operation_id != new.stop_operation_id)
        {
            return Err(Error::Denied);
        }
        let current = h.applied.attest().await.map_err(|_| Error::Denied)?;
        if current.daemon_instance() == h.original.daemon_instance()
            || current.result() != h.original.result()
        {
            return Err(Error::Denied);
        }
        let sample = HealthClient::new(&current)
            .observe()
            .await
            .map_err(|_| Error::Denied)?;
        if sample.result().output_lease_state != OutputLeaseState::Closed
            || sample.result().attempt_fence != AttemptFence::Clear
        {
            return Err(Error::Denied);
        }
        if h.stop.reconcile_stop().await.map_err(|_| Error::Denied)?
            != (StopReconciliation::Stopped {
                operation_id: old.stop_operation_id.clone(),
            })
        {
            return Err(Error::Denied);
        }
        h.start_id = Some(start_id.into());
        h.future_stop = Some(future_stop.clone());
        let mut context = json!({"actor":new.actor});
        if let Some(ticket) = &new.ticket {
            context["ticket"] = json!(ticket);
        }
        let started = session
            .request(json!({"method":"hub.start", "target":new.target,
            "correlation_id":start_id,"timeout_ms":5000,"context":context,"params":{}}))
            .await
            .map_err(|_| Error::Unavailable)?;
        if started["type"] != "reply"
            || started["correlation_id"] != start_id
            || started["result"]["state"] != "applied"
            || started["result"]["operation_id"] != start_id
        {
            return Err(Error::Denied);
        }
        let after = h.applied.attest().await.map_err(|_| Error::Denied)?;
        if after.daemon_instance() != current.daemon_instance()
            || after.result() != current.result()
        {
            return Err(Error::Denied);
        }
        h.recovered = Some(after.clone());
        Ok(after)
    }

    /// Enable only the recovered new daemon and the pinned future obligation.
    /// Never rearms an Enabled/Revoked/Uncertain gate, even after a lost reply.
    pub async fn enable_recovered(&mut self) -> Result<AppliedAttestation> {
        let h = self.handoff.as_ref().ok_or(Error::Denied)?;
        let recovered = h.recovered.as_ref().ok_or(Error::Denied)?;
        let stop = h.future_stop.as_ref().ok_or(Error::Denied)?;
        let after = h.applied.attest().await.map_err(|_| Error::Denied)?;
        if after.daemon_instance() != recovered.daemon_instance()
            || after.result() != recovered.result()
        {
            return Err(Error::Denied);
        }
        enable(&after, stop).await?;
        let sample = HealthClient::new(&after)
            .observe()
            .await
            .map_err(|_| Error::Denied)?;
        if sample.result().lifecycle != Lifecycle::Running
            || sample.result().attempt_fence != AttemptFence::Clear
            || sample.result().output_lease_state != OutputLeaseState::Enabled
        {
            return Err(Error::Denied);
        }
        Ok(after)
    }

    /// Explicit retirement for a trusted-local embedding to reopen the SAME WAL.
    /// This acknowledges a closed/drained gate, not a stopped lifecycle receipt.
    pub async fn retire(&mut self, stop: &EmergencyClient) -> Result<()> {
        let h = self.handoff.as_ref().ok_or(Error::Denied)?;
        if !same_scope(&h.applied, stop) {
            return Err(Error::Denied);
        }
        let current = h.applied.attest().await.map_err(|_| Error::Denied)?;
        let ack = stop.revoke().await.map_err(|_| Error::Denied)?;
        if ack.daemon_instance() != current.daemon_instance()
            || ack.lease() != RevokedLease::Revoked
            || !ack.in_flight_drained()
        {
            return Err(Error::Denied);
        }
        self.reap()
    }

    fn reap(&mut self) -> Result<()> {
        if let Some(child) = &mut self.child {
            if child.try_wait().map_err(|_| Error::Unavailable)?.is_none() {
                child.kill().map_err(|_| Error::Unavailable)?;
            }
            child.wait().map_err(|_| Error::Unavailable)?;
        }
        self.child = None;
        Ok(())
    }
}
impl Drop for ManagedDaemon {
    fn drop(&mut self) {
        let _ = self.reap();
    }
}

fn same_scope(applied: &AppliedClient, stop: &EmergencyClient) -> bool {
    let a = applied.binding();
    let b = stop.binding();
    a.socket == b.socket
        && a.producer_uid == b.producer_uid
        && a.principal == b.principal
        && a.actor == b.actor
        && a.target == b.target
        && a.ticket == b.ticket
}

async fn enable(applied: &AppliedAttestation, stop: &EmergencyClient) -> Result<()> {
    let b = stop.binding();
    let nonce = super::admission::id();
    let a = applied.result();
    let line = local_emergency::exchange_frame(&b.socket, b.producer_uid,
        Arc::new(Arc::new(Semaphore::new(1)).acquire_owned().await.map_err(|_| Error::Full)?),
        json!({"version":1,"method":"enable_output_lease","nonce":nonce,
            "principal":b.principal,"actor":b.actor,"target":b.target,"ticket":b.ticket,
            "params":{"generation":a["generation"],"commit":a["commit"],
                "executable_sha256":a["executable_sha256"],"daemon_instance":applied.daemon_instance()}}))
        .await.map_err(|_| Error::Unavailable)?;
    let reply = local_emergency::decode_reply::<EnableResult>(
        &line,
        "enable_output_lease",
        &nonce,
        [&b.principal, &b.actor, &b.target],
        b.ticket.as_deref(),
    )
    .map_err(|_| Error::Denied)?;
    let r = reply.result;
    if reply.daemon_instance != applied.daemon_instance()
        || r.daemon_instance != applied.daemon_instance()
        || r.lease != "enabled"
        || r.custody != "retained"
        || json!(r.generation) != a["generation"]
        || json!(r.commit) != a["commit"]
        || json!(r.executable_sha256) != a["executable_sha256"]
    {
        return Err(Error::Denied);
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnableResult {
    lease: String,
    generation: u64,
    commit: String,
    executable_sha256: String,
    daemon_instance: String,
    custody: String,
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_reaps_only_owned_child_and_unprepared_launch_is_denied() {
        let mut unrelated = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let mut owner = ManagedDaemon::spawn(Command::new("/bin/sleep").arg("30")).unwrap();
        let pid = owner.child.as_ref().unwrap().id() as libc::pid_t;
        assert!(
            owner
                .launch_replacement(&mut Command::new("/does-not-exist"))
                .is_err()
        );
        assert!(owner.try_wait().unwrap().is_none());
        drop(owner);
        let mut status = 0;
        // SAFETY: this exact child was created above and synchronously reaped.
        assert_eq!(
            unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(unrelated.try_wait().unwrap().is_none());
        unrelated.kill().unwrap();
        unrelated.wait().unwrap();
    }
}
