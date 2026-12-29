use super::{Reply, Request, Service, common_error};
use coglet_proto::{authority::Grant, transport::Session};
use serde_json::{Value, json};
use std::io;

/// `hub.rpc` sits outside the `hub-method` schema. Operator grant requests
/// accept it too, with a null target only.
pub(super) fn grantable_method(method: &Value) -> bool {
    method == coglet_proto::rpc::METHOD || crate::operator::valid_current("hub-method", method)
}

impl Service {
    /// Detach and close any active session whose peer has been revoked.
    pub fn evict_revoked(&self) {
        let revoked: Vec<(String, Session)> = {
            let Ok(mut sessions) = self.sessions.lock() else {
                return;
            };
            let keys: Vec<String> = sessions
                .keys()
                .filter(|k| {
                    k.parse::<iroh::EndpointId>()
                        .is_ok_and(|id| self.kernel.is_peer_revoked(id))
                })
                .cloned()
                .collect();
            if keys.is_empty() {
                return;
            }
            let mut lifetimes = self
                .session_lifetimes
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut removed = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(old) = lifetimes.remove(&key) {
                    old.store(false, std::sync::atomic::Ordering::Release);
                }
                if let Some((_, session)) = sessions.remove(&key) {
                    removed.push((key, session));
                }
            }
            removed
        };
        for (_, session) in revoked {
            session.close(2, b"peer revoked");
        }
    }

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
        let _revocation = self.revocation.lock().await;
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

    // Admitted like revocation, so a dropped socket waiter cannot leave the
    // recovery half done.
    pub(super) async fn allow_peer(
        &self,
        request: Request,
        id: Value,
        op: Value,
    ) -> io::Result<Reply> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid peer.allow");
        let params = &request.value()["params"];
        let peer: iroh::EndpointId = params["peer"]
            .as_str()
            .and_then(|p| p.parse().ok())
            .ok_or_else(invalid)?;
        let grants = params["grants"]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .map(|g| {
                Some(Grant {
                    method: g["method"].as_str()?.to_owned(),
                    target: g["target"].as_str().map(str::to_owned),
                    generation: g["generation"].as_u64()?,
                    expires: g["expires_unix_s"].as_u64()?,
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(invalid)?;
        let _revocation = self.revocation.lock().await;
        let response = match self.kernel.allow_peer(peer, grants).await {
            Ok(()) => Self::non_persisted_applied(&id, &op, json!({"peer": peer.to_string()})),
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
    use crate::operator::{
        PeerIdentity,
        service::{Provisioning, dynamic::DynamicEnrollment},
    };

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

    fn allow(params: Value) -> crate::Result<Request> {
        Request::parse(
            &serde_json::to_vec(&json!({
                "version":"local-1", "operation_id":"01".repeat(16),
                "op":"peer.allow", "timeout_ms":1000, "params":params
            }))
            .unwrap(),
        )
    }

    fn grant(peer: &str, method: &str) -> Value {
        json!({"peer":peer,"method":method,"target":null,"generation":1,"expires_unix_s":100})
    }

    #[test]
    fn peer_allow_params_are_closed() {
        let peer = iroh::SecretKey::generate().public().to_string();
        let other = iroh::SecretKey::generate().public().to_string();
        let rpc = grant(&peer, "hub.rpc");
        for grants in [
            json!([]),
            json!([rpc]),
            json!([rpc, grant(&peer, "hub.status")]),
        ] {
            assert!(allow(json!({"peer":peer,"grants":grants})).is_ok());
        }
        let with = |key: &str, value: Value| {
            let mut g = rpc.clone();
            g[key] = value;
            json!({"peer":peer,"grants":[g]})
        };
        let too_many: Vec<Value> = (0..65)
            .map(|generation| {
                let mut g = rpc.clone();
                g["generation"] = json!(generation);
                g
            })
            .collect();
        for params in [
            json!({}),
            json!({"peer":peer}),
            json!({"peer":"bad","grants":[]}),
            json!({"peer":peer,"grants":{}}),
            json!({"peer":peer,"grants":[],"extra":true}),
            json!({"peer":peer,"grants":[rpc, rpc]}),
            json!({"peer":peer,"grants":too_many}),
            with("peer", json!(other)),
            with("method", json!("hub.unknown")),
            with("target", json!(format!("coglet:{}", "22".repeat(32)))),
            with("generation", json!("1")),
            with("expires_unix_s", json!(null)),
            with("extra", json!(true)),
        ] {
            assert!(allow(params.clone()).is_err(), "{params}");
        }
    }

    #[test]
    fn peer_allow_requires_the_operation_and_grant_ceilings() {
        let peer = iroh::SecretKey::generate().public().to_string();
        let other = iroh::SecretKey::generate().public().to_string();
        let mut policy: Provisioning = serde_json::from_value(json!({
            "uid":42,"actor":format!("coglet:{}", "11".repeat(32)),
            "operations":["peer.allow"],"max_window_ms":0,
            "grants":[{"peer":peer,"method":"hub.rpc","target":null,"max_expires_unix_s":100}]
        }))
        .unwrap();
        policy.validate(42).unwrap();
        let identity = PeerIdentity {
            uid: 42,
            gid: None,
            pid: None,
        };
        let request =
            |peer: &str, grants: Value| allow(json!({"peer":peer,"grants":grants})).unwrap();
        let within = request(&peer, json!([grant(&peer, "hub.rpc")]));
        let empty = request(&peer, json!([]));
        let mut late = grant(&peer, "hub.rpc");
        late["expires_unix_s"] = json!(101);
        let outside = [
            request(&peer, json!([late])),
            request(&peer, json!([grant(&peer, "hub.status")])),
            request(&other, json!([grant(&other, "hub.rpc")])),
            request(&other, json!([])),
        ];
        let mode = |allowed| DynamicEnrollment {
            allowed,
            grants: None,
        };
        for allowed in [false, true] {
            let dynamic = mode(allowed);
            assert!(policy.permits_with_dynamic(identity, &within, &dynamic));
            assert!(policy.permits_with_dynamic(identity, &empty, &dynamic));
            for r in &outside {
                assert_eq!(policy.permits_with_dynamic(identity, r, &dynamic), allowed);
            }
            let stranger = PeerIdentity {
                uid: 43,
                ..identity
            };
            assert!(!policy.permits_with_dynamic(stranger, &within, &dynamic));
        }
        policy.operations = vec!["peer.revoke".into()];
        for allowed in [false, true] {
            assert!(!policy.permits_with_dynamic(identity, &within, &mode(allowed)));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn peer_allow_waits_for_revocation_to_evict_the_session() {
        use crate::operator::server::Handler;
        use coglet_proto::transport::{ALPN, Role};
        use iroh::{Endpoint, EndpointAddr, endpoint::presets};
        use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

        let bind = || {
            Endpoint::builder(presets::Minimal)
                .alpns(vec![ALPN.to_vec()])
                .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
                .unwrap()
                .bind()
        };
        let (hub, device) = (bind().await.unwrap(), bind().await.unwrap());
        let address =
            EndpointAddr::new(hub.id()).with_ip_addr(*hub.bound_sockets().first().unwrap());
        let (dialed, accepted) = tokio::join!(device.connect(address, ALPN), async {
            hub.accept().await.unwrap().await
        });
        let dialed = dialed.unwrap();
        let session = Session::new(accepted.unwrap(), hub.id(), Role::Hub).unwrap();

        let root = tempfile::tempdir().unwrap();
        let kernel = crate::Kernel::open(root.path(), hub.id(), Arc::new(|| Some(1))).unwrap();
        let peer = device.id();
        let id = peer.to_string();
        let provisioning = serde_json::from_value(json!({
            "uid":42,"actor":format!("coglet:{}", "11".repeat(32)),
            "operations":["peer.revoke","peer.allow"],"max_window_ms":0,
            "grants":[{"peer":id,"method":"hub.rpc","target":null,"max_expires_unix_s":100}]
        }))
        .unwrap();
        let service = Arc::new(Service::new(kernel.clone(), 42, provisioning).unwrap());
        service.attach(session).unwrap();
        let pin = service.session_lifetimes.lock().unwrap()[&id].clone();
        let operate = |op: &str, params: Value| {
            let request = Request::parse(
                &serde_json::to_vec(&json!({
                    "version":"local-1", "operation_id":"01".repeat(16),
                    "op":op, "timeout_ms":1000, "params":params
                }))
                .unwrap(),
            )
            .unwrap();
            let service = service.clone();
            tokio::spawn(async move {
                let identity = PeerIdentity {
                    uid: 42,
                    gid: None,
                    pid: None,
                };
                let reply = service.admit(identity, request).await.unwrap();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                reply.response(deadline).await.unwrap()
            })
        };

        let (revoke, allow) = {
            // Holding the session map stops revocation between commit and eviction.
            let _sessions = service.sessions.lock().unwrap();
            let revoke = operate("peer.revoke", json!({"peer":id}));
            let started = std::time::Instant::now();
            while !kernel.is_peer_revoked(peer) {
                assert!(started.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
            let allow = operate("peer.allow", json!({"peer":id,"grants":[]}));
            std::thread::sleep(Duration::from_millis(300));
            assert!(kernel.is_peer_revoked(peer), "recovery overtook eviction");
            (revoke, allow)
        };
        for operation in [revoke, allow] {
            let response = operation.await.unwrap();
            assert_eq!(response["receipt"]["state"], "applied", "{response}");
        }
        assert!(!kernel.is_peer_revoked(peer));
        assert!(service.gateway_session(&id).is_none());
        assert!(!service.sessions.lock().unwrap().contains_key(&id));
        assert!(!pin.load(Ordering::Acquire));
        tokio::time::timeout(Duration::from_secs(5), dialed.closed())
            .await
            .unwrap();
        hub.close().await;
        device.close().await;
    }
}
