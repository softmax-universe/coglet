//! Revocation retires admitted attempts and refuses queued dispatches.
use coglet_hub::mcp_gateway::*;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Condvar, Mutex, mpsc},
    time::Duration,
};
#[derive(Default)]
struct Vendor {
    gate: (Mutex<(bool, bool)>, Condvar),
    bodies: Mutex<Vec<Vec<u8>>>,
}
impl VendorSessions for Vendor {
    fn create_session(&self, _: &SessionSpec) -> Result<VendorSession, VendorError> {
        Ok(VendorSession {
            session_id: "session".into(),
            mcp_url: "https://vendor.test/mcp".into(),
        })
    }
    fn delete_session(&self, _: &str) -> Result<(), VendorError> {
        Ok(())
    }
    fn forward(
        &self,
        _: &VendorSession,
        request: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError> {
        self.bodies.lock().unwrap().push(request.body);
        let mut g = self.gate.0.lock().unwrap();
        g.0 = true;
        self.gate.1.notify_all();
        while !g.1 {
            g = self.gate.1.wait(g).unwrap();
        }
        Ok(UpstreamResponse {
            status: 200,
            content_type: Some("application/json".into()),
            mcp_session_id: None,
            body: serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"result":{}})).unwrap(),
        })
    }
}
fn setup() -> (Arc<Gateway>, Arc<Vendor>, LeaseGrant) {
    let vendor = Arc::new(Vendor::default());
    let policy = GatewayPolicy {
        nodes: BTreeMap::from([("node".into(), NodePolicy::from_credential("credential"))]),
        servers: BTreeMap::from([(
            "gmail".into(),
            ServerPolicy {
                required_arguments: Default::default(),
                toolkit: "gmail".into(),
                vendor_user_id: "user".into(),
                reviewed_tools: BTreeSet::from(["GOOD".into()]),
                accounts: vec![AccountBinding {
                    id: "work".into(),
                    label: "Work".into(),
                    connected_account_id: "ca".into(),
                }],
                nodes: BTreeSet::from(["node".into()]),
            },
        )]),
    };
    let gateway = Arc::new(
        Gateway::new(
            policy,
            vendor.clone(),
            GatewayConfig::new("https://hub.test/mcp/v1/gateway"),
            None,
        )
        .unwrap(),
    );
    let grant = gateway
        .issue_lease(
            "credential",
            &LeaseRequest {
                adapter: ADAPTER_NAME.into(),
                server: "gmail".into(),
                account: Some("work".into()),
            },
        )
        .unwrap();
    (gateway, vendor, grant)
}
fn req(token: &str) -> GatewayRequest {
    GatewayRequest {method:"POST".into(),headers:vec![("authorization".into(),format!("Bearer {token}")),("content-type".into(),"application/json".into())],body:br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"EVIL","name":"GOOD","arguments":{}}}"#.to_vec()}
}
#[test]
fn revocation_waits_for_admitted_attempt_then_no_further_dispatch() {
    let (gateway, vendor, grant) = setup();
    let token = grant.secrets[0].clone();
    let worker = {
        let gw = gateway.clone();
        let token = token.clone();
        std::thread::spawn(move || gw.handle_gateway(req(&token)))
    };
    let mut gate = vendor.gate.0.lock().unwrap();
    while !gate.0 {
        gate = vendor.gate.1.wait(gate).unwrap();
    }
    drop(gate);
    let (tx, rx) = mpsc::channel();
    let revoker = {
        let gw = gateway.clone();
        std::thread::spawn(move || tx.send(gw.revoke_lease(&grant.lease_id)).unwrap())
    };
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    vendor.gate.0.lock().unwrap().1 = true;
    vendor.gate.1.notify_all();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
    revoker.join().unwrap();
    assert_eq!(
        worker.join().unwrap().unwrap_err(),
        GatewayError::Unauthenticated
    );
    assert_eq!(
        gateway.handle_gateway(req(&token)).unwrap_err(),
        GatewayError::Unauthenticated
    );
    let bodies = vendor.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    let body = String::from_utf8(bodies[0].clone()).unwrap();
    assert!(!body.contains("EVIL")); // canonical authorized interpretation only
    assert_eq!(body.matches("\"name\"").count(), 1);
}
