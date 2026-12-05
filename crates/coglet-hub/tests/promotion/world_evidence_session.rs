//! Native evidence-owner lifecycle controls, not boot-change or probation proof.
//! The negative injects unreadable retained time, never a fabricated OS epoch.
use super::*;
use coglet_hub::build::operator::OperatorAuthority;
use coglet_hub::kernel::promotion::{PromotionAuthority, SupervisorEvidenceSession};

type Guard = (String, String, String, bool, bool, bool);
fn guard(db: &rusqlite::Connection) -> Guard {
    db.query_row(
        "SELECT s.boot,s.origin_ms,s.high_ms,c.pending,c.reported,s.faulted FROM promotion_clock_check c JOIN promotion_supervisor_clock s USING(singleton)", [],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
    ).unwrap()
}
fn retain(label: &str, name: &str, value: &Value) {
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let path = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(name), serde_json::to_vec(value).unwrap()).unwrap();
    }
}
fn custody(db: &rusqlite::Connection) -> Vec<(String, Vec<Vec<String>>)> {
    admission_atomic::custody(db)
        .into_iter()
        // Clock diagnostic/audit writes are allowed; all candidate, receipt,
        // allocation, command, private-state and signing bytes remain exact.
        .filter(|(table, _)| {
            !matches!(
                table.as_str(),
                "audit" | "promotion_clock_check" | "promotion_supervisor_clock"
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn refuse_dispatch(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    target: &str,
    operation: &str,
    session: &coglet_proto::transport::Session,
    authority: Arc<OperatorAuthority>,
    signer: Arc<InstalledSigner>,
    boundary: &Arc<CrashBoundary>,
    source: &SupervisorEvidenceSession,
    label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let original_guard = guard(&db);
    assert!(original_guard.3 && !original_guard.4 && !original_guard.5);
    let before = custody(&db);
    let before_requests = boundary.requests.lock().unwrap().clone();
    let report = serde_json::to_value(authority.report()).unwrap();
    assert_eq!(report["status"], "passed");
    // Deliberate retained-state corruption, not an OS reboot simulation. The
    // real sampler and original source are unchanged; no repair is attempted.
    assert_eq!(
        db.execute(
            "UPDATE promotion_supervisor_clock SET high_ms='unverifiable' WHERE singleton=1",
            []
        )
        .unwrap(),
        1
    );
    assert!(source.now_ms().is_err());
    assert!(authority.now_ms().is_err());
    let dispatch = kernel
        .dispatch_promotion(
            target,
            operation,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await;
    assert!(
        matches!(dispatch, Err(coglet_hub::Error::Denied)),
        "{dispatch:?}"
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        *boundary.requests.lock().unwrap(),
        before_requests,
        "source refusal precedes every transport poll"
    );
    for table in [
        "promotion_dispatch_signing_v1",
        "promotion_dispatch_attempts",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        handler
            .installed_patch_basis(target, reader)
            .await
            .unwrap()
            .applied(),
        original
    );
    assert_eq!(serde_json::to_value(authority.report()).unwrap(), report);
    assert_eq!(
        custody(&db),
        before,
        "source refusal preserves complete non-clock custody"
    );
    assert_eq!(
        custody(&rusqlite::Connection::open(root.join("kernel.db")).unwrap()),
        before
    );
    let after = guard(&db);
    assert_eq!((&after.0, &after.1), (&original_guard.0, &original_guard.1));
    assert_eq!(after.2, "unverifiable");
    assert!(after.3 && !after.4 && !after.5);
    retain(
        label,
        "source-dispatch-refused.json",
        &json!({
            "original_guard":original_guard,"guard_after_refusal":after,"dispatch":format!("{dispatch:?}"),
            "report":report,"receiver":original,"signing_calls":0,"transport_requests_added":0,
            "custody_before":before,"custody_after":custody(&db),
            "limitation":"retained guard corruption before dispatch, NOT actual changed OS boot epoch or native probation recovery"
        }),
    );
}

pub(super) fn finish_refused(
    source: SupervisorEvidenceSession,
    store: &mut Store,
    db: &rusqlite::Connection,
    label: &str,
) {
    let before = custody(db);
    assert!(matches!(
        source.finish(store),
        Err(coglet_hub::Error::Denied)
    ));
    let finished = guard(db);
    assert!(finished.3 && !finished.4 && finished.5, "{finished:?}");
    assert_eq!(custody(db), before);
    let mut reopened = Store::open(db.path().unwrap()).unwrap();
    assert!(matches!(
        SupervisorEvidenceSession::begin(&mut reopened),
        Err(coglet_hub::Error::Denied)
    ));
    let refused = guard(db);
    assert!(refused.3 && refused.4 && refused.5, "{refused:?}");
    assert_eq!(
        custody(db),
        before,
        "reopen cannot revive or replace the failed attempt"
    );
    retain(
        label,
        "source-retirement-refused.json",
        &json!({
            "after_finish":finished,"after_reopen_refusal":refused,
            "limitation":"terminal source refusal retains pending and fault; no authority reconstruction or failed-candidate re-evaluation"
        }),
    );
}

pub(super) async fn finish_applied(
    source: SupervisorEvidenceSession,
    store: &mut Store,
    db: &rusqlite::Connection,
    kernel: &Kernel,
    label: &str,
) {
    let before = custody(db);
    let pending = guard(db);
    assert!(pending.3 && !pending.4 && !pending.5);
    let retired = source
        .finish(store)
        .expect("all original native callback owners are gone");
    let finished = guard(db);
    assert_eq!((&finished.0, &finished.1), (&pending.0, &pending.1));
    assert!(!finished.3 && !finished.4 && !finished.5);
    assert_eq!(finished.2.parse::<u64>().unwrap(), retired.continuous_ms());
    assert!(retired.continuous_ms() >= pending.2.parse::<u64>().unwrap());
    // This is only a new clock observation, NEVER new candidate authority.
    // The already opened Kernel obtains its own Store writer.
    let observed = kernel.promotion_time().await.unwrap();
    assert_eq!(observed.boot_identity(), retired.boot_identity());
    assert!(observed.continuous_ms() >= retired.continuous_ms());
    assert_eq!(
        custody(db),
        before,
        "terminal retirement never changes native application custody"
    );
    let audits: Vec<Value> = db
        .prepare("SELECT record FROM audit ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str(&r.unwrap()).unwrap())
        .collect();
    assert!(
        audits
            .iter()
            .any(|a| a["method"] == "operator.promotion_clock"
                && a["reason"] == "evidence_session_retired"
                && a["outcome"] == "observed")
    );
    retain(
        label,
        "source-retired-after-native-activation.json",
        &json!({
            "before":pending,"retired":finished,"after_observation":guard(db),
            "retired_ms":retired.continuous_ms(),"observed_ms":observed.continuous_ms(),
            "clock_audits":audits.into_iter().filter(|a| a["method"] == "operator.promotion_clock").collect::<Vec<_>>(),
            "limitation":"clean terminal teardown after native activation, NOT probation completion, host-death authority recovery or permission to re-evaluate a burned candidate"
        }),
    );
}
