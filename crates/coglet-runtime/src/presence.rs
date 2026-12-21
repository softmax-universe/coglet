//! Runtime-side ADR-0045 & ADR-0036 presence tracker.
//!
//! Tracks the cogent's latest router-attested `Presence` snapshot, deduplicates
//! router-originated notifications (`presence.changed`, `presence.check_in`,
//! forwarded `presence.request`) by `correlation_id`, decides when local
//! absent-coglet sends to the attention must forward to the router, and stamps
//! outbound `presence.request` frames strictly from the hosted coglet identity.
use crate::{Result, cbor, digest, validate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_DEDUP_IDS: usize = 4096;
const MAX_BUFFERED_NOTIFICATIONS: usize = 256;
const MAX_REASON_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceSnapshot {
    pub cogent: String,
    pub attention: String,
    pub present: Vec<String>,
    pub limit: u8,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveredCheckIn {
    pub correlation_id: String,
    pub cogent: String,
    pub coglet: String,
    pub status: Value,
    pub held: Vec<Value>,
    pub dropped: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardedPresenceRequest {
    pub correlation_id: String,
    pub cogent: String,
    pub coglet: String,
    pub urgency: String,
    pub reason: String,
    pub context: Value,
}

/// Runtime-local presence state learned from the authenticated attending router.
#[derive(Clone, Debug)]
pub struct PresenceTracker {
    expected_cogent: String,
    hosted_coglets: BTreeSet<String>,
    snapshot: Option<PresenceSnapshot>,
    seen_notifications: BTreeMap<String, String>,
    seen_order: VecDeque<String>,
    check_ins: Vec<DeliveredCheckIn>,
    forwarded_requests: Vec<ForwardedPresenceRequest>,
}

impl PresenceTracker {
    pub fn new(expected_cogent: String, hosted_coglets: impl IntoIterator<Item = String>) -> Self {
        Self {
            expected_cogent,
            hosted_coglets: hosted_coglets.into_iter().collect(),
            snapshot: None,
            seen_notifications: BTreeMap::new(),
            seen_order: VecDeque::new(),
            check_ins: Vec::new(),
            forwarded_requests: Vec::new(),
        }
    }

    pub fn expected_cogent(&self) -> &str {
        &self.expected_cogent
    }

    pub fn register_hosted(&mut self, coglet: String) {
        self.hosted_coglets.insert(coglet);
    }

    pub fn snapshot(&self) -> Option<&PresenceSnapshot> {
        self.snapshot.as_ref()
    }

    pub fn check_ins(&self) -> &[DeliveredCheckIn] {
        &self.check_ins
    }

    pub fn drain_check_ins(&mut self) -> Vec<DeliveredCheckIn> {
        std::mem::take(&mut self.check_ins)
    }

    pub fn forwarded_requests(&self) -> &[ForwardedPresenceRequest] {
        &self.forwarded_requests
    }

    pub fn drain_forwarded_requests(&mut self) -> Vec<ForwardedPresenceRequest> {
        std::mem::take(&mut self.forwarded_requests)
    }

    fn check_router_and_dedup(&mut self, sender_hub: &str, request: &Value) -> Result<bool> {
        if sender_hub != self.expected_cogent {
            return Err("permission_denied".into());
        }
        let cogent = request["params"]["cogent"]
            .as_str()
            .ok_or("invalid_argument")?;
        if cogent != self.expected_cogent {
            return Err("permission_denied".into());
        }
        let corr = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?
            .to_owned();
        let req_digest = digest(&cbor(request)?);
        if let Some(prev_digest) = self.seen_notifications.get(&corr) {
            return if *prev_digest == req_digest {
                Ok(true) // Exact duplicate retry: acknowledge {} without re-applying.
            } else {
                Err("conflict".into())
            };
        }
        while self.seen_notifications.len() >= MAX_DEDUP_IDS {
            if let Some(oldest) = self.seen_order.pop_front() {
                self.seen_notifications.remove(&oldest);
            } else {
                break;
            }
        }
        self.seen_order.push_back(corr.clone());
        self.seen_notifications.insert(corr, req_digest);
        Ok(false)
    }

    /// Apply a router-originated `presence.changed` notification.
    /// Rejects non-router senders, unknown cogents, and conflicting ID reuse;
    /// updates tracked snapshot monotonically by revision.
    pub fn apply_changed(&mut self, sender_hub: &str, request: &Value) -> Result<Value> {
        validate("presence-changed-request", request).map_err(|_| "invalid_argument".to_owned())?;
        if self.check_router_and_dedup(sender_hub, request)? {
            return Ok(json!({}));
        }
        let params = &request["params"];
        let incoming = PresenceSnapshot {
            cogent: params["cogent"]
                .as_str()
                .ok_or("invalid_argument")?
                .to_owned(),
            attention: params["attention"]
                .as_str()
                .ok_or("invalid_argument")?
                .to_owned(),
            present: params["present"]
                .as_array()
                .ok_or("invalid_argument")?
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or("invalid_argument"))
                .collect::<std::result::Result<Vec<_>, _>>()?,
            limit: u8::try_from(params["limit"].as_u64().ok_or("invalid_argument")?)
                .map_err(|_| "invalid_argument")?,
            revision: params["revision"].as_u64().ok_or("invalid_argument")?,
        };
        let should_update = self
            .snapshot
            .as_ref()
            .is_none_or(|current| incoming.revision > current.revision);
        if should_update {
            self.snapshot = Some(incoming);
        }
        Ok(json!({}))
    }

    /// Apply a router-originated `presence.check_in` notification addressed to
    /// the attention coglet hosted on this runtime.
    pub fn apply_check_in(&mut self, sender_hub: &str, request: &Value) -> Result<Value> {
        validate("presence-check_in-request", request)
            .map_err(|_| "invalid_argument".to_owned())?;
        if self.check_router_and_dedup(sender_hub, request)? {
            return Ok(json!({}));
        }
        let params = &request["params"];
        if self.check_ins.len() >= MAX_BUFFERED_NOTIFICATIONS {
            self.check_ins.remove(0);
        }
        self.check_ins.push(DeliveredCheckIn {
            correlation_id: request["correlation_id"].as_str().unwrap().to_owned(),
            cogent: params["cogent"].as_str().unwrap().to_owned(),
            coglet: params["coglet"].as_str().unwrap().to_owned(),
            status: params["status"].clone(),
            held: params["held"].as_array().cloned().unwrap_or_default(),
            dropped: params["dropped"].as_u64().unwrap_or(0),
        });
        Ok(json!({}))
    }

    /// Apply a router-forwarded `presence.request` notification addressed to
    /// the local attention coglet. Never re-originates it as a coglet request.
    pub fn apply_forwarded_request(&mut self, sender_hub: &str, request: &Value) -> Result<Value> {
        validate("presence-request-request", request).map_err(|_| "invalid_argument".to_owned())?;
        let reason = request["params"]["reason"]
            .as_str()
            .ok_or("invalid_argument")?;
        if reason.is_empty() || reason.len() > MAX_REASON_BYTES {
            return Err("invalid_argument".into());
        }
        if self.check_router_and_dedup(sender_hub, request)? {
            return Ok(json!({}));
        }
        let params = &request["params"];
        if self.forwarded_requests.len() >= MAX_BUFFERED_NOTIFICATIONS {
            self.forwarded_requests.remove(0);
        }
        self.forwarded_requests.push(ForwardedPresenceRequest {
            correlation_id: request["correlation_id"].as_str().unwrap().to_owned(),
            cogent: params["cogent"].as_str().unwrap().to_owned(),
            coglet: params["coglet"].as_str().unwrap().to_owned(),
            urgency: params["urgency"].as_str().unwrap().to_owned(),
            reason: reason.to_owned(),
            context: request["context"].clone(),
        });
        Ok(json!({}))
    }

    /// ADR-0036 & ADR-0045 local-delivery rule:
    /// A runtime that would otherwise deliver locally because sender and
    /// attention share it MUST forward absent-coglet traffic addressed to
    /// attention through the router so every hold, bound, correlation bypass,
    /// and check-in belongs to the router.
    ///
    /// Fails closed (returns `true` = forward to router) if presence state has
    /// not yet been learned from the router and `sender != target`.
    pub fn should_forward_to_router(&self, sender: &str, target: &str) -> bool {
        if sender == target {
            return false;
        }
        let Some(snapshot) = &self.snapshot else {
            return true;
        };
        if target != snapshot.attention {
            return false;
        }
        !snapshot.present.iter().any(|p| p == sender)
    }

    /// Construct an outbound `presence.request` frame whose `params.coglet` and
    /// `context.actor` are stamped strictly from this runtime's authenticated
    /// hosted coglet binding — NEVER from guest payload alone.
    pub fn build_stamped_request(
        &self,
        hosted_coglet: &str,
        urgency: &str,
        reason: &str,
        correlation_id: &str,
        timeout_ms: u64,
        ticket: Option<&str>,
    ) -> Result<Value> {
        if !self.hosted_coglets.contains(hosted_coglet) {
            return Err("permission_denied: coglet is not hosted on this runtime".into());
        }
        if reason.is_empty() || reason.len() > MAX_REASON_BYTES {
            return Err("invalid_argument: reason exceeds 1..=1024 UTF-8 bytes".into());
        }
        let mut context = json!({"actor": hosted_coglet});
        if let Some(t) = ticket {
            context["ticket"] = json!(t);
        }
        let request = json!({
            "method": "presence.request",
            "target": Value::Null,
            "correlation_id": correlation_id,
            "timeout_ms": timeout_ms,
            "params": {
                "cogent": self.expected_cogent,
                "coglet": hosted_coglet,
                "urgency": urgency,
                "reason": reason,
            },
            "context": context,
        });
        validate("presence-request-request", &request)?;
        Ok(request)
    }
}
