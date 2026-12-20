//! Vendor creation is admitted before IO, not merely checked at publication.
use coglet_hub::mcp_gateway::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
struct Vendor {
    creates: AtomicUsize,
    deletes: AtomicUsize,
    fail: AtomicBool,
    paused: AtomicBool,
    gate: (Mutex<bool>, Condvar),
}
impl Vendor {
    fn wait_for_create(&self) {
        let entered = self.gate.0.lock().unwrap();
        let (_guard, timeout) = self
            .gate
            .1
            .wait_timeout_while(entered, Duration::from_secs(5), |entered| !*entered)
            .unwrap();
        assert!(!timeout.timed_out(), "vendor creation did not start");
    }
    fn release(&self) {
        let _guard = self.gate.0.lock().unwrap();
        self.paused.store(false, Ordering::SeqCst);
        self.gate.1.notify_all();
    }
}
impl VendorSessions for Vendor {
    fn create_session(&self, _: &SessionSpec) -> Result<VendorSession, VendorError> {
        let n = self.creates.fetch_add(1, Ordering::SeqCst);
        let mut entered = self.gate.0.lock().unwrap();
        *entered = true;
        self.gate.1.notify_all();
        while self.paused.load(Ordering::SeqCst) {
            let (guard, timeout) = self
                .gate
                .1
                .wait_timeout(entered, Duration::from_secs(5))
                .unwrap();
            entered = guard;
            assert!(!timeout.timed_out(), "test must release vendor creation");
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(VendorError::InvalidResponse);
        }
        Ok(VendorSession {
            session_id: format!("session-{n}"),
            mcp_url: "https://vendor.test/mcp".into(),
        })
    }
    fn delete_session(&self, _: &str) -> Result<(), VendorError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn forward(
        &self,
        _: &VendorSession,
        _: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError> {
        panic!("issuance test must not forward")
    }
}
fn policy() -> GatewayPolicy {
    GatewayPolicy {
        nodes: BTreeMap::from([
            ("node-a".into(), NodePolicy::from_credential("credential-a")),
            ("node-b".into(), NodePolicy::from_credential("credential-b")),
        ]),
        servers: BTreeMap::from([(
            "gmail".into(),
            ServerPolicy {
                required_arguments: Default::default(),
                toolkit: "gmail".into(),
                vendor_user_id: "user".into(),
                reviewed_tools: BTreeSet::from(["GMAIL_FETCH_EMAILS".into()]),
                accounts: vec![],
                nodes: BTreeSet::from(["node-a".into(), "node-b".into()]),
            },
        )]),
    }
}
fn request() -> LeaseRequest {
    LeaseRequest {
        adapter: ADAPTER_NAME.into(),
        server: "gmail".into(),
        account: None,
    }
}
fn config() -> GatewayConfig {
    GatewayConfig::new("https://hub.test/mcp/v1/gateway")
}
fn gw(vendor: Arc<Vendor>, cfg: GatewayConfig, now: Arc<AtomicU64>) -> Arc<Gateway> {
    Arc::new(
        Gateway::new(
            policy(),
            vendor,
            cfg,
            Some(Arc::new(move || now.load(Ordering::SeqCst))),
        )
        .unwrap(),
    )
}

#[test]
fn in_progress_creation_counts_against_node_and_global_limits() {
    for global in [false, true] {
        let vendor = Arc::new(Vendor::default());
        vendor.paused.store(true, Ordering::SeqCst);
        let mut cfg = config();
        if global {
            cfg.max_total_leases = 1;
        } else {
            cfg.max_leases_per_node = 1;
        }
        let gateway = gw(vendor.clone(), cfg, Arc::new(AtomicU64::new(100)));
        let worker = {
            let gateway = gateway.clone();
            std::thread::spawn(move || gateway.issue_lease("credential-a", &request()))
        };
        vendor.wait_for_create();
        let credential = if global {
            "credential-b"
        } else {
            "credential-a"
        };
        let refused = gateway.issue_lease(credential, &request());
        vendor.release();
        let grant = worker.join().unwrap().unwrap();
        assert_eq!(refused.unwrap_err(), GatewayError::Exhausted);
        assert_eq!(vendor.creates.load(Ordering::SeqCst), 1);
        assert_eq!(gateway.active_lease_count(), 1);
        gateway.revoke_lease(&grant.lease_id);
        // Reservation released after successful publication and subsequent revoke.
        gateway.issue_lease(credential, &request()).unwrap();
    }
}

#[test]
fn policy_revocation_does_not_free_still_running_creation_reservation() {
    let vendor = Arc::new(Vendor::default());
    vendor.paused.store(true, Ordering::SeqCst);
    let mut cfg = config();
    cfg.max_total_leases = 1;
    let gateway = gw(vendor.clone(), cfg, Arc::new(AtomicU64::new(100)));
    let worker = {
        let gateway = gateway.clone();
        std::thread::spawn(move || gateway.issue_lease("credential-a", &request()))
    };
    vendor.wait_for_create();
    gateway.update_policy(policy());
    let refused = gateway.issue_lease("credential-b", &request());
    vendor.release();
    assert_eq!(worker.join().unwrap().unwrap_err(), GatewayError::Denied);
    assert_eq!(refused.unwrap_err(), GatewayError::Exhausted);
    assert_eq!(vendor.creates.load(Ordering::SeqCst), 1);
    assert_eq!(vendor.deletes.load(Ordering::SeqCst), 1);
    gateway.issue_lease("credential-b", &request()).unwrap();
}

#[test]
fn failed_creation_releases_capacity_but_not_attempt_budget() {
    let vendor = Arc::new(Vendor::default());
    vendor.fail.store(true, Ordering::SeqCst);
    let mut cfg = config();
    cfg.max_leases_per_node = 1;
    cfg.max_lease_attempts_per_window = 2;
    let now = Arc::new(AtomicU64::new(100));
    let gateway = gw(vendor.clone(), cfg, now.clone());
    for _ in 0..2 {
        assert_eq!(
            gateway.issue_lease("credential-a", &request()).unwrap_err(),
            GatewayError::Upstream
        );
    }
    assert_eq!(
        gateway.issue_lease("credential-a", &request()).unwrap_err(),
        GatewayError::Exhausted
    );
    assert_eq!(vendor.creates.load(Ordering::SeqCst), 2);
    // Rollback must not replenish a consumed budget.
    now.store(1, Ordering::SeqCst);
    assert_eq!(
        gateway.issue_lease("credential-a", &request()).unwrap_err(),
        GatewayError::Exhausted
    );
    // Replacing policy while retaining the node must not reset its budget either.
    gateway.update_policy(policy());
    assert_eq!(
        gateway.issue_lease("credential-a", &request()).unwrap_err(),
        GatewayError::Exhausted
    );
    now.store(160, Ordering::SeqCst);
    vendor.fail.store(false, Ordering::SeqCst);
    gateway.issue_lease("credential-a", &request()).unwrap();
    assert_eq!(vendor.creates.load(Ordering::SeqCst), 3);
}

#[test]
fn create_then_revoke_churn_is_rate_limited_and_budgets_are_per_node() {
    let vendor = Arc::new(Vendor::default());
    let mut cfg = config();
    cfg.max_lease_attempts_per_window = 1;
    let gateway = gw(vendor.clone(), cfg, Arc::new(AtomicU64::new(100)));
    let grant = gateway.issue_lease("credential-a", &request()).unwrap();
    gateway.revoke_lease(&grant.lease_id);
    assert_eq!(
        gateway.issue_lease("credential-a", &request()).unwrap_err(),
        GatewayError::Exhausted
    );
    gateway.issue_lease("credential-b", &request()).unwrap();
    assert_eq!(vendor.creates.load(Ordering::SeqCst), 2);
}

#[test]
fn duplicate_credentials_never_select_last_node_in_initial_or_updated_policy() {
    for initial in [false, true] {
        let vendor = Arc::new(Vendor::default());
        let mut ambiguous = policy();
        ambiguous
            .nodes
            .insert("node-a".into(), NodePolicy::from_credential("credential-b"));
        let gateway = Gateway::new(
            if initial { ambiguous.clone() } else { policy() },
            vendor.clone(),
            config(),
            None,
        )
        .unwrap();
        if !initial {
            gateway.update_policy(ambiguous);
        }
        assert_eq!(
            gateway.issue_lease("credential-b", &request()).unwrap_err(),
            GatewayError::Unauthenticated
        );
        assert_eq!(vendor.creates.load(Ordering::SeqCst), 0);
        // Fixing the policy restores the unique identity normally.
        gateway.update_policy(policy());
        gateway.issue_lease("credential-b", &request()).unwrap();
    }
}

#[test]
fn unauthenticated_request_does_not_trigger_vendor_cleanup() {
    let vendor = Arc::new(Vendor::default());
    let now = Arc::new(AtomicU64::new(100));
    let gateway = gw(vendor.clone(), config(), now.clone());
    gateway.issue_lease("credential-a", &request()).unwrap();
    now.store(1001, Ordering::SeqCst);
    assert_eq!(
        gateway.issue_lease("unregistered", &request()).unwrap_err(),
        GatewayError::Unauthenticated
    );
    assert_eq!(vendor.deletes.load(Ordering::SeqCst), 0);
    gateway.sweep();
    assert_eq!(vendor.deletes.load(Ordering::SeqCst), 1);
}

#[test]
fn debug_never_emits_request_response_or_session_secrets() {
    let secret = "test-private-body-and-session";
    let items = [
        format!(
            "{:?}",
            GatewayRequest {
                method: "POST".into(),
                headers: vec![("authorization".into(), secret.into())],
                body: secret.as_bytes().to_vec()
            }
        ),
        format!(
            "{:?}",
            GatewayResponse {
                status: 200,
                content_type: None,
                mcp_session_id: Some(secret.into()),
                body: secret.as_bytes().to_vec()
            }
        ),
        format!(
            "{:?}",
            UpstreamRequest {
                body: secret.as_bytes().to_vec(),
                mcp_session_id: Some(secret.into()),
                protocol_version: None,
                timeout: Duration::from_secs(1)
            }
        ),
        format!(
            "{:?}",
            UpstreamResponse {
                status: 200,
                content_type: None,
                mcp_session_id: Some(secret.into()),
                body: secret.as_bytes().to_vec()
            }
        ),
        format!(
            "{:?}",
            VendorSession {
                session_id: secret.into(),
                mcp_url: format!("https://vendor.test/{secret}")
            }
        ),
    ];
    for output in items {
        assert!(!output.contains(secret));
        assert!(output.contains("redacted"));
    }
}

#[test]
fn zero_issuance_limits_are_rejected() {
    for field in 0..4 {
        let mut cfg = config();
        match field {
            0 => cfg.max_total_leases = 0,
            1 => cfg.max_leases_per_node = 0,
            2 => cfg.max_lease_attempts_per_window = 0,
            _ => cfg.lease_attempt_window_secs = 0,
        }
        assert!(matches!(
            Gateway::new(policy(), Arc::new(Vendor::default()), cfg, None),
            Err(GatewayError::BadRequest(_))
        ));
    }
}
