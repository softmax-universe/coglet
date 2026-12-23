//! Real private SQLite journal and subprocess crash/recovery; no vendor network.
#![cfg(unix)]
use coglet_hub::mcp_gateway::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
#[derive(Default)]
struct Vendor {
    next: AtomicUsize,
    fail_create: AtomicBool,
    fail_delete: AtomicBool,
    deleted: Mutex<Vec<String>>,
}
impl VendorSessions for Vendor {
    fn create_session(&self, _: &SessionSpec) -> Result<VendorSession, VendorError> {
        let n = self.next.fetch_add(1, Ordering::SeqCst);
        if self.fail_create.load(Ordering::SeqCst) {
            return Err(VendorError::Timeout);
        }
        Ok(VendorSession {
            session_id: format!("session-{n}"),
            mcp_url: "https://vendor.test/mcp".into(),
        })
    }
    fn delete_session(&self, id: &str) -> Result<(), VendorError> {
        self.deleted.lock().unwrap().push(id.into());
        if self.fail_delete.load(Ordering::SeqCst) {
            Err(VendorError::Timeout)
        } else {
            Ok(())
        }
    }
    fn forward(
        &self,
        _: &VendorSession,
        _: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError> {
        panic!("no calls in custody tests")
    }
}
fn gateway(vendor: Arc<Vendor>, journal: Arc<SessionJournal>) -> Gateway {
    gateway_config(
        vendor,
        journal,
        GatewayConfig::new("https://hub.test/mcp/v1/gateway"),
    )
}
fn gateway_config(
    vendor: Arc<Vendor>,
    journal: Arc<SessionJournal>,
    config: GatewayConfig,
) -> Gateway {
    Gateway::with_journal(
        GatewayPolicy {
            nodes: BTreeMap::from([("node".into(), NodePolicy::from_credential("credential"))]),
            servers: BTreeMap::from([(
                "gmail".into(),
                ServerPolicy {
                    required_arguments: Default::default(),
                    toolkit: "gmail".into(),
                    vendor_user_id: "user".into(),
                    reviewed_tools: BTreeSet::from(["READ_TOOL".into()]),
                    accounts: vec![],
                    nodes: BTreeSet::from(["node".into()]),
                },
            )]),
        },
        vendor,
        config,
        None,
        journal,
    )
    .unwrap()
}
fn request() -> LeaseRequest {
    LeaseRequest {
        adapter: ADAPTER_NAME.into(),
        server: "gmail".into(),
        account: None,
    }
}
fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

#[test]
fn failed_deletions_survive_restart_and_consume_bounded_capacity() {
    let dir = private_dir();
    let vendor = Arc::new(Vendor::default());
    vendor.fail_delete.store(true, Ordering::SeqCst);
    let journal = Arc::new(SessionJournal::open(dir.path(), 2).unwrap());
    let gw = gateway(vendor.clone(), journal.clone());
    for _ in 0..2 {
        let grant = gw.issue_lease("credential", &request()).unwrap();
        gw.revoke_lease(&grant.lease_id);
    }
    assert_eq!(gw.active_lease_count(), 0);
    assert_eq!(journal.counts().unwrap(), (2, 0));
    assert_eq!(
        gw.issue_lease("credential", &request()).unwrap_err(),
        GatewayError::Exhausted
    );
    assert_eq!(vendor.next.load(Ordering::SeqCst), 2);
    drop(gw);
    drop(journal);
    let journal = Arc::new(SessionJournal::open(dir.path(), 2).unwrap());
    let gw = gateway(vendor.clone(), journal.clone());
    assert_eq!(gw.retry_vendor_deletions(), 2);
    vendor.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(gw.retry_vendor_deletions(), 0);
    assert_eq!(journal.counts().unwrap(), (0, 0));
    gw.issue_lease("credential", &request()).unwrap();
}

#[test]
fn unknown_creation_outcome_survives_restart_is_not_retried_or_forgotten() {
    let dir = private_dir();
    let vendor = Arc::new(Vendor::default());
    vendor.fail_create.store(true, Ordering::SeqCst);
    let journal = Arc::new(SessionJournal::open(dir.path(), 1).unwrap());
    let gw = gateway(vendor.clone(), journal.clone());
    assert_eq!(
        gw.issue_lease("credential", &request()).unwrap_err(),
        GatewayError::Unavailable
    );
    assert_eq!(journal.counts().unwrap(), (1, 1));
    drop(gw);
    drop(journal);
    let journal = Arc::new(SessionJournal::open(dir.path(), 1).unwrap());
    let gw = gateway(vendor.clone(), journal.clone());
    assert_eq!(gw.retry_vendor_deletions(), 1);
    assert_eq!(
        gw.issue_lease("credential", &request()).unwrap_err(),
        GatewayError::Exhausted
    );
    assert_eq!(vendor.next.load(Ordering::SeqCst), 1);
    assert!(vendor.deleted.lock().unwrap().is_empty());
    assert_eq!(journal.counts().unwrap(), (1, 1));
}

#[test]
fn journal_crash_child() {
    let Some(dir) = std::env::var_os("MCP_JOURNAL_CRASH_CHILD") else {
        return;
    };
    let journal = Arc::new(SessionJournal::open(Path::new(&dir), 2).unwrap());
    let gw = gateway(Arc::new(Vendor::default()), journal.clone());
    let grant = gw.issue_lease("credential", &request()).unwrap();
    assert_eq!(journal.counts().unwrap(), (1, 0));
    // Write the only node token outside the database for the parent's no-leak assertion.
    fs::write(Path::new(&dir).join("test-token"), &grant.secrets[0]).unwrap();
    unsafe {
        libc::kill(libc::getpid(), libc::SIGKILL);
    }
    unreachable!();
}

#[test]
fn abrupt_process_death_recovers_previously_active_sessions_without_credentials() {
    use std::os::unix::process::ExitStatusExt;
    let dir = private_dir();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "mcp_gateway_cleanup::journal_crash_child",
            "--nocapture",
        ])
        .env("MCP_JOURNAL_CRASH_CHILD", dir.path())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    let token = fs::read_to_string(dir.path().join("test-token")).unwrap();
    let bytes = fs::read(dir.path().join("sessions.sqlite3")).unwrap();
    assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()));
    assert_eq!(
        fs::metadata(dir.path().join("sessions.sqlite3"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let journal = Arc::new(SessionJournal::open(dir.path(), 2).unwrap());
    let vendor = Arc::new(Vendor::default());
    let gw = gateway(vendor.clone(), journal.clone());
    assert_eq!(gw.active_lease_count(), 0);
    assert_eq!(gw.retry_vendor_deletions(), 0);
    assert_eq!(*vendor.deleted.lock().unwrap(), vec!["session-0"]);
    assert_eq!(journal.counts().unwrap(), (0, 0));
}

#[test]
fn journal_rejects_second_owner_unsafe_permissions_symlink_and_hardlink() {
    let dir = private_dir();
    let journal = SessionJournal::open(dir.path(), 2).unwrap();
    assert!(SessionJournal::open(dir.path(), 2).is_err());
    drop(journal);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(SessionJournal::open(dir.path(), 2).is_err());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let other = private_dir();
    let db = dir.path().join("sessions.sqlite3");
    fs::rename(&db, other.path().join("original.sqlite3")).unwrap();
    std::os::unix::fs::symlink(other.path().join("original.sqlite3"), &db).unwrap();
    assert!(SessionJournal::open(dir.path(), 2).is_err());
    fs::remove_file(&db).unwrap();
    fs::hard_link(other.path().join("original.sqlite3"), &db).unwrap();
    assert!(SessionJournal::open(dir.path(), 2).is_err());
}
#[test]
fn journal_opens_below_a_symlinked_ancestor_but_not_through_a_symlinked_directory() {
    let root = private_dir();
    let real = root.path().join("real");
    let journal_dir = real.join("journal");
    fs::create_dir_all(&journal_dir).unwrap();
    fs::set_permissions(&journal_dir, fs::Permissions::from_mode(0o700)).unwrap();
    // macOS reaches its default temporary directory through /var -> /private/var.
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    SessionJournal::open(&alias.join("journal"), 2).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&journal_dir, &link).unwrap();
    assert!(SessionJournal::open(&link, 2).is_err());
}
#[test]
fn deletion_retry_batches_are_bounded_and_failures_do_not_starve_later_sessions() {
    let vendor = Arc::new(Vendor::default());
    vendor.fail_delete.store(true, Ordering::SeqCst);
    let journal = Arc::new(SessionJournal::in_memory(40).unwrap());
    let gw = gateway(vendor.clone(), journal);
    // Per-node attempt budget is 32 per minute; stop at 32, then use a fresh
    // credential identity under trusted policy replacement for the remaining 8.
    for n in 0..40 {
        if n == 32 {
            gw.update_policy(GatewayPolicy::default());
            let policy = GatewayPolicy {
                nodes: BTreeMap::from([("node".into(), NodePolicy::from_credential("credential"))]),
                servers: BTreeMap::from([(
                    "gmail".into(),
                    ServerPolicy {
                        required_arguments: Default::default(),
                        toolkit: "gmail".into(),
                        vendor_user_id: "user".into(),
                        reviewed_tools: BTreeSet::from(["READ_TOOL".into()]),
                        accounts: vec![],
                        nodes: BTreeSet::from(["node".into()]),
                    },
                )]),
            };
            gw.update_policy(policy);
        }
        let grant = gw.issue_lease("credential", &request()).unwrap();
        gw.revoke_lease(&grant.lease_id);
    }
    vendor.deleted.lock().unwrap().clear();
    assert_eq!(gw.retry_vendor_deletions(), 40);
    let first = vendor.deleted.lock().unwrap().clone();
    assert_eq!(first.len(), 32);
    assert_eq!(gw.retry_vendor_deletions(), 40);
    let all = vendor.deleted.lock().unwrap().clone();
    assert_eq!(all.len(), 64);
    assert_eq!(all.into_iter().collect::<BTreeSet<_>>().len(), 40);
}
#[test]
fn failed_retirements_rotate_and_share_retry_budget_with_durable_work() {
    let dir = private_dir();
    let journal = Arc::new(SessionJournal::open(dir.path(), 64).unwrap());
    let vendor = Arc::new(Vendor::default());
    vendor.fail_delete.store(true, Ordering::SeqCst);
    let mut config = GatewayConfig::new("https://hub.test/mcp/v1/gateway");
    config.max_leases_per_node = 64;
    config.max_lease_attempts_per_window = 64;
    let gw = gateway_config(vendor.clone(), journal.clone(), config);
    // Create all leases before the storage-fault health latch blocks issuance.
    let grants: Vec<_> = (0..48)
        .map(|_| gw.issue_lease("credential", &request()).unwrap())
        .collect();
    // Eight normal durable deletion obligations coexist with forty failed
    // active->delete transitions. Both populations keep failing across retries.
    for grant in &grants[..8] {
        gw.revoke_lease(&grant.lease_id);
    }
    let db = rusqlite::Connection::open(dir.path().join("sessions.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER deny_retirement BEFORE UPDATE OF phase ON mcp_sessions WHEN NEW.phase='delete' AND OLD.phase='active' BEGIN SELECT RAISE(FAIL,'injected write fault'); END;").unwrap();
    for grant in &grants[8..] {
        gw.revoke_lease(&grant.lease_id);
    }
    vendor.deleted.lock().unwrap().clear();
    for _ in 0..4 {
        let before = vendor.deleted.lock().unwrap().len();
        assert_eq!(gw.retry_vendor_deletions(), usize::MAX);
        let calls = vendor.deleted.lock().unwrap();
        let batch = &calls[before..];
        assert!(batch.len() <= 32);
        assert_eq!(batch.iter().collect::<BTreeSet<_>>().len(), batch.len());
        // Durable work gets attempts even while failed transitions exceed 32.
        assert!(batch.iter().any(|id| id == "session-0"));
    }
    let attempted: BTreeSet<_> = vendor.deleted.lock().unwrap().iter().cloned().collect();
    assert_eq!(attempted.len(), 48);
    assert_eq!(journal.counts().unwrap(), (48, 0));
    db.execute_batch("DROP TRIGGER deny_retirement;").unwrap();
    vendor.fail_delete.store(false, Ordering::SeqCst);
    for _ in 0..4 {
        assert_eq!(gw.retry_vendor_deletions(), usize::MAX);
    }
    assert_eq!(journal.counts().unwrap(), (0, 0));
    assert_eq!(
        gw.issue_lease("credential", &request()).unwrap_err(),
        GatewayError::Unavailable
    );
}

#[test]
fn retirement_write_fault_is_retried_live_and_never_reports_clean_shutdown() {
    for filesystem in [false, true] {
        let dir = private_dir();
        let journal = Arc::new(SessionJournal::open(dir.path(), 2).unwrap());
        let vendor = Arc::new(Vendor::default());
        vendor.fail_delete.store(true, Ordering::SeqCst);
        let gw = gateway(vendor.clone(), journal.clone());
        let grant = gw.issue_lease("credential", &request()).unwrap();
        let db = rusqlite::Connection::open(dir.path().join("sessions.sqlite3")).unwrap();
        if filesystem {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
        } else {
            db.execute_batch("CREATE TRIGGER deny_retirement BEFORE UPDATE OF phase ON mcp_sessions WHEN NEW.phase='delete' BEGIN SELECT RAISE(FAIL,'injected write fault'); END;").unwrap();
        }
        gw.revoke_lease(&grant.lease_id);
        if filesystem {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        } else {
            db.execute_batch("DROP TRIGGER deny_retirement;").unwrap();
        }
        assert_eq!(gw.active_lease_count(), 0);
        assert_eq!(journal.counts().unwrap(), (1, 0));
        assert_ne!(gw.retry_vendor_deletions(), 0);
        // Recovery does not require a process restart to revisit the active row.
        vendor.fail_delete.store(false, Ordering::SeqCst);
        assert_eq!(gw.retry_vendor_deletions(), usize::MAX);
        assert_eq!(journal.counts().unwrap(), (0, 0));
        assert!(vendor.deleted.lock().unwrap().len() >= 3);
        // Health latch remains fail-closed after best-effort live repair.
        assert_eq!(
            gw.issue_lease("credential", &request()).unwrap_err(),
            GatewayError::Unavailable
        );
        drop(db);
        drop(gw);
        drop(journal);
        let journal = Arc::new(SessionJournal::open(dir.path(), 2).unwrap());
        let gw = gateway(vendor.clone(), journal);
        assert_eq!(gw.retry_vendor_deletions(), 0);
        gw.issue_lease("credential", &request()).unwrap();
    }
}
