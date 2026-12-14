//! Deterministic policy/lease-IO interleavings, independent of vendor timing.
use coglet_hub::mcp_gateway::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Default)]
struct PausedVendor {
    gate: (Mutex<(bool, bool)>, Condvar),
    deleted: Mutex<Vec<String>>,
}
impl VendorSessions for PausedVendor {
    fn create_session(&self, _: &SessionSpec) -> Result<VendorSession, VendorError> {
        let mut gate = self.gate.0.lock().unwrap();
        gate.0 = true;
        self.gate.1.notify_all();
        while !gate.1 {
            gate = self.gate.1.wait(gate).unwrap();
        }
        Ok(VendorSession {
            session_id: "session-paused".into(),
            mcp_url: "https://vendor.test/mcp".into(),
        })
    }
    fn delete_session(&self, id: &str) -> Result<(), VendorError> {
        self.deleted.lock().unwrap().push(id.into());
        Ok(())
    }
    fn forward(
        &self,
        _: &VendorSession,
        _: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError> {
        panic!("test must never forward")
    }
}
impl PausedVendor {
    fn wait(&self) {
        let mut gate = self.gate.0.lock().unwrap();
        while !gate.0 {
            gate = self.gate.1.wait(gate).unwrap();
        }
    }
    fn release(&self) {
        self.gate.0.lock().unwrap().1 = true;
        self.gate.1.notify_all();
    }
}
fn policy() -> GatewayPolicy {
    GatewayPolicy {
        nodes: BTreeMap::from([("node".into(), NodePolicy::from_credential("credential"))]),
        servers: BTreeMap::from([(
            "gmail".into(),
            ServerPolicy {
                required_arguments: Default::default(),
                toolkit: "gmail".into(),
                vendor_user_id: "user".into(),
                reviewed_tools: BTreeSet::from(["GMAIL_FETCH_EMAILS".into()]),
                accounts: vec![AccountBinding {
                    id: "work".into(),
                    label: "Work".into(),
                    connected_account_id: "ca-original".into(),
                }],
                nodes: BTreeSet::from(["node".into()]),
            },
        )]),
    }
}
fn request() -> LeaseRequest {
    LeaseRequest {
        adapter: ADAPTER_NAME.into(),
        server: "gmail".into(),
        account: Some("work".into()),
    }
}
fn gateway(vendor: Arc<PausedVendor>) -> Arc<Gateway> {
    Arc::new(
        Gateway::new(
            policy(),
            vendor,
            GatewayConfig::new("https://hub.test/mcp/v1/gateway"),
            None,
        )
        .unwrap(),
    )
}
#[test]
fn policy_change_then_restore_cannot_publish_pending_lease() {
    let vendor = Arc::new(PausedVendor::default());
    let gw = gateway(vendor.clone());
    let worker = {
        let gw = gw.clone();
        std::thread::spawn(move || gw.issue_lease("credential", &request()))
    };
    vendor.wait();
    gw.update_policy(GatewayPolicy::default());
    gw.update_policy(policy());
    vendor.release();
    assert_eq!(worker.join().unwrap().unwrap_err(), GatewayError::Denied);
    assert_eq!(gw.active_lease_count(), 0);
    assert_eq!(*vendor.deleted.lock().unwrap(), vec!["session-paused"]);
}
#[test]
fn node_revocation_during_lease_io_prevents_later_publication() {
    let vendor = Arc::new(PausedVendor::default());
    let gw = gateway(vendor.clone());
    let worker = {
        let gw = gw.clone();
        std::thread::spawn(move || gw.issue_lease("credential", &request()))
    };
    vendor.wait();
    assert_eq!(gw.revoke_node("node"), 0); // no lease exists yet
    vendor.release();
    assert_eq!(worker.join().unwrap().unwrap_err(), GatewayError::Denied);
    assert_eq!(gw.active_lease_count(), 0);
}
#[test]
fn same_label_account_remap_and_credential_rotation_revoke_leases() {
    for rotate in [false, true] {
        let vendor = Arc::new(PausedVendor::default());
        vendor.release();
        let gw = gateway(vendor);
        let grant = gw.issue_lease("credential", &request()).unwrap();
        let debug = format!("{grant:?}");
        assert!(!debug.contains(&grant.secrets[0]));
        let mut next = policy();
        if rotate {
            next.nodes
                .insert("node".into(), NodePolicy::from_credential("new-credential"));
        } else {
            next.servers.get_mut("gmail").unwrap().accounts[0].connected_account_id =
                "ca-replacement".into();
        }
        assert_eq!(gw.update_policy(next), 1);
        assert_eq!(gw.active_lease_count(), 0);
    }
}
#[test]
fn cleartext_listener_refuses_nonloopback_bind() {
    let gw = gateway(Arc::new(PausedVendor::default()));
    let result = GatewayServer::bind("0.0.0.0:0".parse().unwrap(), gw, ServerConfig::default());
    assert!(matches!(result, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied));
}
