use super::{Reply, Request, Service, common_error};
use serde_json::{Value, json};
use std::io;

impl Service {
    // Complete revocation and eviction during admission, not in a cancellable
    // socket waiter: the durable fence must always retire active sessions.
    pub(super) async fn revoke_peer(
        &self,
        request: Request,
        id: Value,
        op: Value,
    ) -> io::Result<Reply> {
        let peer = request.value()["params"]["peer"]
            .as_str()
            .unwrap_or_default()
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid peer"))?;
        let response = match self.kernel.revoke_peer(peer).await {
            Ok(()) => {
                self.evict_revoked();
                Self::non_persisted_applied(&id, &op, json!({"peer": peer.to_string()}))
            }
            Err(error) => {
                let typed = common_error(&error);
                Self::non_persisted_failed(
                    &id,
                    &op,
                    typed["code"].as_str().unwrap_or("permission_denied"),
                    typed["message"].as_str().unwrap_or("permission_denied"),
                    false,
                )
            }
        };
        Ok(Reply::Admitted(tokio::sync::watch::channel(response).1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::{PeerIdentity, service::Provisioning};

    #[test]
    fn peer_revoke_is_closed_and_requires_explicit_uid_operation() {
        let peer = iroh::SecretKey::generate().public().to_string();
        let request = |params| {
            Request::parse(
                &serde_json::to_vec(&json!({
                    "version":"local-1", "operation_id":"01".repeat(16),
                    "op":"peer.revoke", "timeout_ms":1000, "params":params
                }))
                .unwrap(),
            )
        };
        let valid = request(json!({"peer":peer})).unwrap();
        for params in [
            json!({}),
            json!({"peer":"bad"}),
            json!({"peer":peer,"extra":true}),
        ] {
            assert!(request(params).is_err());
        }
        let mut policy: Provisioning = serde_json::from_value(json!({
            "uid":42,"actor":format!("coglet:{}", "11".repeat(32)),
            "operations":["peer.revoke"],"max_window_ms":0,"grants":[]
        }))
        .unwrap();
        policy.validate(42).unwrap();
        let identity = PeerIdentity {
            uid: 42,
            gid: None,
            pid: None,
        };
        assert!(policy.permits(identity, &valid));
        assert!(!policy.permits(
            PeerIdentity {
                uid: 43,
                ..identity
            },
            &valid
        ));
        policy.operations.clear();
        assert!(!policy.permits(identity, &valid));
    }
}
