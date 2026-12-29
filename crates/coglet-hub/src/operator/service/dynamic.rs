//! What dynamic enrollment adds to the exact `operator.grants` ceilings.
use super::{PeerIdentity, Provisioning, Request, Service, peer};
use crate::{Error, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// One method and target that bounded dynamic enrollment may grant.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicGrant {
    pub method: String,
    pub target: Option<String>,
}

/// Trusted startup configuration, never populated from socket input.
#[derive(Clone, Default)]
pub(crate) struct DynamicEnrollment {
    pub(crate) allowed: bool,
    /// Absent means any grantable method and target, for any peer. Present
    /// means only these, and only for peers that `operator.grants` never names.
    pub(crate) grants: Option<Arc<[DynamicGrant]>>,
}

impl Service {
    /// Bounds what [`Service::with_dynamic_enrollment`] may grant. An empty
    /// list grants nothing. Without dynamic enrollment it has no effect.
    pub fn with_dynamic_enrollment_grants(mut self, grants: Vec<DynamicGrant>) -> Result<Self> {
        if grants.len() > 64
            || grants.iter().any(|g| {
                !peer::grantable_method(&json!(g.method))
                    || !crate::operator::valid_current("hub-target", &json!(g.target))
                    || (g.method == coglet_proto::rpc::METHOD && g.target.is_some())
            })
        {
            return Err(Error::Invalid);
        }
        self.dynamic.grants = Some(grants.into());
        Ok(self)
    }
}

impl Provisioning {
    pub(crate) fn permits_with_dynamic(
        &self,
        peer: PeerIdentity,
        request: &Request,
        dynamic: &DynamicEnrollment,
    ) -> bool {
        if self.permits(peer, request) {
            return true;
        }
        if !dynamic.allowed {
            return false;
        }
        let r = request.value();
        if peer.uid != self.uid || !self.operations.iter().any(|op| r["op"] == *op) {
            return false;
        }
        let p = &r["params"];
        let may_grant = |g: &Value| {
            self.permits_grant(g) || (dynamic_shape(g) && self.within_bound(g, dynamic))
        };
        match r["op"].as_str() {
            // A revocation only removes authority, so the bound does not apply.
            Some("grant.revoke") => dynamic_shape(p),
            Some("grant.provision") => may_grant(p),
            Some("enrollment.invite" | "peer.allow") => p["grants"]
                .as_array()
                .is_some_and(|gs| gs.iter().all(may_grant)),
            _ => false,
        }
    }

    fn within_bound(&self, p: &Value, dynamic: &DynamicEnrollment) -> bool {
        dynamic.grants.as_ref().is_none_or(|bound| {
            !self.grants.iter().any(|g| p["peer"] == g.peer)
                && bound
                    .iter()
                    .any(|g| p["method"] == g.method && p["target"] == json!(g.target))
        })
    }
}

fn dynamic_shape(p: &Value) -> bool {
    p["peer"]
        .as_str()
        .is_some_and(|s| s.parse::<iroh::EndpointId>().is_ok())
        && peer::grantable_method(&p["method"])
        && crate::operator::valid_current("hub-target", &p["target"])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(op: &str, params: Value) -> Result<Request> {
        Request::parse(
            &serde_json::to_vec(&json!({
                "version":"local-1", "operation_id":"01".repeat(16),
                "op":op, "timeout_ms":1000, "params":params
            }))
            .unwrap(),
        )
    }

    fn grant(peer: &str, method: &str, target: Value) -> Value {
        json!({"peer":peer,"method":method,"target":target,"generation":1,"expires_unix_s":100})
    }

    fn invite(peer: &str, grants: Value) -> Result<Request> {
        parse(
            "enrollment.invite",
            json!({"window_id":"01".repeat(16),"expected_device":peer,
                "secret_sha256":"ab".repeat(32),"ttl_ms":1000,"grants":grants}),
        )
    }

    fn revoke(peer: &str, method: &str, target: Value) -> Result<Request> {
        parse(
            "grant.revoke",
            json!({"peer":peer,"method":method,"target":target,"generation":2}),
        )
    }

    #[test]
    fn hub_rpc_is_accepted_only_with_a_null_target() {
        let peer = iroh::SecretKey::generate().public().to_string();
        let coglet = json!(format!("coglet:{}", "22".repeat(32)));
        for (target, ok) in [(Value::Null, true), (coglet, false)] {
            let g = grant(&peer, "hub.rpc", target.clone());
            assert_eq!(parse("grant.provision", g.clone()).is_ok(), ok);
            assert_eq!(invite(&peer, json!([g])).is_ok(), ok);
            assert_eq!(revoke(&peer, "hub.rpc", target).is_ok(), ok);
        }
        let unknown = grant(&peer, "hub.unknown", Value::Null);
        assert!(parse("grant.provision", unknown).is_err());
    }

    #[test]
    fn bounded_dynamic_enrollment_grants_only_the_listed_methods() {
        let named = iroh::SecretKey::generate().public().to_string();
        let fresh = iroh::SecretKey::generate().public().to_string();
        let coglet = json!(format!("coglet:{}", "22".repeat(32)));
        let policy: Provisioning = serde_json::from_value(json!({
            "uid":42,"actor":format!("coglet:{}", "11".repeat(32)),
            "operations":["grant.provision","grant.revoke","enrollment.invite"],
            "max_window_ms":0,
            "grants":[{"peer":named,"method":"hub.status","target":null,"max_expires_unix_s":100}]
        }))
        .unwrap();
        policy.validate(42).unwrap();
        let identity = PeerIdentity {
            uid: 42,
            gid: None,
            pid: None,
        };
        let bound: Vec<DynamicGrant> = serde_json::from_value(json!([
            {"method":"device.register","target":null},
            {"method":"hub.rpc","target":null}
        ]))
        .unwrap();
        let dynamic = DynamicEnrollment {
            allowed: true,
            grants: Some(bound.into()),
        };
        let permits = |r: Result<Request>| {
            policy.permits_with_dynamic(identity, &r.unwrap(), &dynamic)
        };
        let device = grant(&fresh, "device.register", Value::Null);
        let rpc = grant(&fresh, "hub.rpc", Value::Null);
        assert!(permits(invite(&fresh, json!([device, rpc]))));
        assert!(permits(parse("grant.provision", rpc.clone())));
        for refused in [
            grant(&fresh, "hub.events", Value::Null),
            grant(&fresh, "hub.realtime_token", Value::Null),
            grant(&fresh, "device.register", coglet),
        ] {
            assert!(!permits(invite(&fresh, json!([rpc, refused]))));
            assert!(!permits(parse("grant.provision", refused.clone())));
        }
        // A peer that `operator.grants` names keeps exactly its own ceilings.
        let own = grant(&named, "hub.status", Value::Null);
        let listed = grant(&named, "hub.rpc", Value::Null);
        assert!(permits(invite(&named, json!([own]))));
        assert!(!permits(invite(&named, json!([own, listed]))));
        assert!(!permits(parse("grant.provision", listed)));
        assert!(permits(revoke(&fresh, "hub.events", Value::Null)));
    }
}
