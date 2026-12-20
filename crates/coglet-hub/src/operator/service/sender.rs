//! Trusted-local client sender. This is an embedding API, NOT a hub or local-2
//! wire extension. The caller supplies OS-authenticated peer credentials.
use super::Service;
use crate::{Error, Result, operator::PeerIdentity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// An exact client provenance scope. No wildcard, UID-derived actor, implied
/// method, or ticket union. Loaded by the trusted service owner, never the client.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SenderMapping {
    pub actor: String,
    pub ticket: Option<String>,
    pub device: String,
    pub target: String,
    pub methods: Vec<String>,
    pub write_paths: Vec<String>,
    /// Explicitly validated original relay sources (event.source must match).
    pub inbox_senders: Vec<String>,
    pub max_expires_unix_s: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SenderPolicy {
    pub uid: u32,
    pub mappings: Vec<SenderMapping>,
}
pub(crate) fn method_allowed(method: &str) -> bool {
    matches!(
        method,
        "manage.write"
            | "manage.pause"
            | "manage.step"
            | "hub.inbox"
            | "hub.receipt"
            | "hub.cancel"
    )
}
/// Extract provenance without changing the original envelope or ticket absence.
pub(crate) fn context(request: &Value) -> Value {
    if matches!(
        request["method"].as_str(),
        Some("manage.write" | "hub.inbox")
    ) {
        let mut c = json!({"actor":request["params"]["actor"]});
        if let Some(ticket) = request["params"].get("ticket") {
            c["ticket"] = ticket.clone();
        }
        c
    } else {
        request["context"].clone()
    }
}
impl SenderPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.mappings.len() > 64 {
            return Err(Error::Invalid);
        }
        for (i, m) in self.mappings.iter().enumerate() {
            let mut c = json!({"actor":m.actor});
            if let Some(t) = &m.ticket {
                c["ticket"] = json!(t);
            }
            if !crate::operator::valid_current("hub-context", &c)
                || !crate::operator::valid_current("coglet-id", &json!(m.target))
                || m.device.parse::<iroh::EndpointId>().is_err()
                || m.methods.is_empty()
                || m.methods.len() > 6
                || m.methods
                    .iter()
                    .enumerate()
                    .any(|(i, v)| !method_allowed(v) || m.methods[..i].contains(v))
                || m.write_paths.len() > 64
                || m.inbox_senders.len() > 64
                || m.write_paths
                    .iter()
                    .any(|p| !crate::operator::valid_current("hub-write-path", &json!(p)))
                || m.inbox_senders
                    .iter()
                    .any(|s| !crate::operator::valid_current("source-id", &json!(s)))
                || self.mappings[..i].iter().any(|old| {
                    old.actor == m.actor && old.ticket == m.ticket && old.target == m.target
                })
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
    pub(crate) fn digest(&self) -> String {
        hex::encode(Sha256::digest(
            serde_json::to_vec(self).expect("sender policy"),
        ))
    }
    pub(crate) fn mapping(&self, request: &Value) -> Result<&SenderMapping> {
        let c = context(request);
        self.mappings
            .iter()
            .find(|m| {
                Some(m.actor.as_str()) == c["actor"].as_str()
                    && m.ticket.as_deref() == c["ticket"].as_str()
                    && request["target"] == m.target
            })
            .ok_or(Error::Denied)
    }
}
impl Service {
    /// Trusted-local startup/reconfiguration only. Empty mappings retire this
    /// UID's old policy. Existing Service clones cannot revive a retired digest.
    pub async fn configure_sender(&self, policy: SenderPolicy) -> Result<()> {
        policy.validate()?;
        let mut selected = self.sender_policy.lock().await;
        let policy = Arc::new(policy);
        self.kernel.provision_sender_policy(policy.clone()).await?;
        *selected = Some(policy);
        Ok(())
    }
    /// Production client-originated sender. `peer` MUST come from authenticated
    /// OS credentials supplied by the embedding operator, never client JSON.
    /// `request` is a current frozen hub-request, with the client's exact context.
    /// All six method names are canonical; local-1/local-2 remain unchanged.
    pub async fn send_client(&self, peer: PeerIdentity, request: Value) -> Result<Value> {
        if !crate::operator::valid_current("hub-request", &request)
            || !request["method"].as_str().is_some_and(method_allowed)
        {
            return Err(Error::Invalid);
        }
        let policy = self
            .sender_policy
            .lock()
            .await
            .clone()
            .ok_or(Error::Denied)?;
        if peer.uid != policy.uid {
            return Err(Error::Denied);
        }
        let m = policy.mapping(&request)?;
        let session = self.gateway_session(&m.device).ok_or(Error::Denied)?.1;
        self.kernel
            .send_client(peer, request, policy, session)
            .await
    }
}
