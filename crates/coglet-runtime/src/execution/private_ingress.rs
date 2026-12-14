//! Trusted-local supervisor admission, not a wire protocol or authentication API.
//! The host must authenticate the original person/node/peer before minting context.
use crate::{Result, RuntimeService, SurfaceSession};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Original authenticated metadata retained in the existing event WAL frame.
/// These claims are supplied by the trusted host, never inferred from grants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateIngressReceipt {
    pub person: String,
    pub node: String,
    pub peer: String,
    pub actor: String,
    pub source: String,
    pub owner_epoch: u64,
    pub event_id: String,
    pub event: Value,
}

/// Process-local original-session custody; not serializable or cloneable.
/// Mint only at the authenticated receiver, never from an untrusted event body.
pub struct PrivateIngressContext {
    person: String,
    node: String,
    peer: String,
    actor: String,
    owner_epoch: u64,
    event_id: String,
    source: String,
    grant_epoch: u64,
    live: Arc<AtomicBool>,
    coordinator: Arc<std::sync::Mutex<()>>,
    revision: u64,
    event: Value,
}

impl SurfaceSession {
    /// Capture the ORIGINAL authenticated identity and explicit ownership epoch.
    /// This does not grant authority: admission rechecks the durable owner/actor,
    /// current session, event schema and ordinary operation/resource grants.
    #[allow(clippy::too_many_arguments)]
    pub fn private_ingress_context(
        &self,
        person: &str,
        node: &str,
        peer: &str,
        actor: &str,
        owner_epoch: u64,
        event_id: &str,
        event: &Value,
    ) -> Result<PrivateIngressContext> {
        for value in [person, node, peer, actor, event_id] {
            if value.is_empty() || value.len() > 1024 {
                return Err("permission_denied".into());
            }
        }
        if owner_epoch == 0 {
            return Err("permission_denied".into());
        }
        self.native_entry_binding().check_transport()?;
        let (coordinator, revision) = self.private_ingress_coordinator()?;
        Ok(PrivateIngressContext {
            person: person.into(),
            node: node.into(),
            peer: peer.into(),
            actor: actor.into(),
            owner_epoch,
            event_id: event_id.into(),
            source: self.surface().into(),
            grant_epoch: self.grant_epoch(),
            live: self.private_ingress_live(),
            coordinator,
            revision,
            event: event.clone(),
        })
    }
}

impl RuntimeService {
    /// Admit the unchanged original event with its original identity in ONE WAL
    /// frame. Reserves the existing surface commit gate without waiting while
    /// the caller owns the service mutex. No external callback,
    /// effects, new storage, synthesized source or grant-derived ownership epoch.
    pub fn admit_private_ingress(
        &mut self,
        session: &SurfaceSession,
        context: PrivateIngressContext,
        now: u64,
    ) -> Result<PrivateIngressReceipt> {
        let commit_gate = self.surface_commit_gate.clone();
        let _commit = commit_gate.try_lock().map_err(|_| "permission_denied")?;
        let event = &context.event;
        let kind = event["kind"].as_str().ok_or("permission_denied")?;
        if !Arc::ptr_eq(&context.coordinator, &self.surface_commit_gate)
            || !Arc::ptr_eq(&context.live, &session.private_ingress_live())
            || !context.live.load(Ordering::SeqCst)
            || context.source != session.surface()
            || context.grant_epoch != session.grant_epoch()
            || event["source"] != context.source
            || self.private_check(&context.source, kind, &context.actor)?
                != (context.owner_epoch, context.revision)
            || self.state.runtime.unresolved_attempt.is_some()
            || self
                .state
                .private_ingress_receipts
                .contains_key(&context.event_id)
            || self.state.private_ingress_receipts.len() >= 4096
        {
            return Err("permission_denied".into());
        }
        session.native_entry_binding().check_transport()?;
        let receipt = PrivateIngressReceipt {
            person: context.person,
            node: context.node,
            peer: context.peer,
            actor: context.actor,
            source: context.source,
            owner_epoch: context.owner_epoch,
            event_id: context.event_id,
            event: event.clone(),
        };
        // Receipt metadata and original event are joined before the sole commit.
        self.record_surface_event_joined(session, event, now, |next| {
            next.private_ingress_receipts
                .insert(receipt.event_id.clone(), receipt.clone());
            Ok(())
        })?;
        Ok(receipt)
    }

    /// Historical custody only, NEVER an admission/execution permit. The host
    /// must apply its private disclosure policy before exposing these bytes.
    pub fn private_ingress_receipt(&self, event_id: &str) -> Option<PrivateIngressReceipt> {
        self.state.private_ingress_receipts.get(event_id).cloned()
    }
}
