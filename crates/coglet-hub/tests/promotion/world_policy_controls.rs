//! Refusal controls joined to ONE authentic compiled-world evaluation per Store.
//! No report rewrite, reevaluation, signature, receiver mutation or gate rearm.
//! Approval is unsupported here; a denied reference is NOT approval revocation.
use super::*;
use coglet_hub::build::operator::OperatorAuthority;
use coglet_hub::kernel::promotion::PromotionAuthority;

pub(super) fn rejected_record(
    db: &rusqlite::Connection,
    caller: &PromotionCaller,
    request: &Value,
    reply: &Value,
    original: &Value,
    reason: &str,
) -> Value {
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], reason, "{reply}");
    let (input, context, response): (Vec<u8>, String, Vec<u8>) = db.query_row(
        "SELECT input,context,response FROM promotion_receipts WHERE actor=?1 AND target=?2 AND id=?3",
        rusqlite::params![caller.actor, request["coglet"].as_str().unwrap(), request["correlation_id"].as_str().unwrap()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!(coglet_proto::wire::decode(&input).unwrap(), *request);
    assert_eq!(
        serde_json::from_str::<Value>(&context).unwrap(),
        json!(caller)
    );
    assert_eq!(coglet_proto::wire::decode(&response).unwrap(), *reply);
    let raw: String = db.query_row(
        "SELECT record FROM audit WHERE json_extract(record,'$.correlation_id')=?1 AND json_extract(record,'$.operation')=?2",
        rusqlite::params![request["correlation_id"].as_str().unwrap(), request["op"].as_str().unwrap()],
        |r| r.get(0),
    ).unwrap();
    let audit: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(audit["phase"], "rejected");
    assert_eq!(audit["reason"], reason);
    assert_eq!(audit["actor"], caller.actor);
    assert_eq!(audit["coglet"], request["coglet"]);
    assert_eq!(audit["generation"], original["generation"]);
    assert_eq!(audit["before_commit"], original["commit"]);
    assert_eq!(audit["after_commit"], original["commit"]);
    assert_eq!(audit["evidence_refs"], json!([]));
    audit
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn role_and_tamper(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    policy: &Value,
    proposal: &Value,
    authority: Arc<OperatorAuthority>,
    label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before = super::admission_atomic::custody(&db);
    let mut wrong_role = policy.clone();
    wrong_role["control_role"] = json!("fast_loop");
    wrong_role["human_approval"] = json!(true);
    // This fails the separately enrolled role, not the approval requirement.
    assert!(matches!(
        kernel
            .install_policy(coglet_proto::wire::encode(&wrong_role).unwrap(), None)
            .await,
        Err(coglet_hub::Error::Invalid)
    ));
    assert_eq!(super::admission_atomic::custody(&db), before);
    let mut controls = Vec::new();
    for (index, pointer, wrong, reason) in [
        (0, "/policy_revision", json!("ff".repeat(16)), "conflict"),
        (
            1,
            "/gates/0/evidence_ref",
            json!("forged:world"),
            "permission_denied",
        ),
        (
            2,
            "/gates/0/checked_at_ms",
            json!(u64::MAX),
            "permission_denied",
        ),
        (
            3,
            "/gates/0/status",
            json!(if authority.report().status == "passed" {
                "rejected"
            } else {
                "passed"
            }),
            "permission_denied",
        ),
    ] {
        let mut request = proposal.clone();
        request["correlation_id"] = json!(format!("e{index}").repeat(16));
        *request.pointer_mut(pointer).unwrap() = wrong;
        let response = coglet_proto::wire::decode(
            &kernel
                .promotion_request(
                    caller.clone(),
                    coglet_proto::wire::encode(&request).unwrap(),
                    authority.clone(),
                )
                .await
                .unwrap(),
        )
        .unwrap();
        let audit = rejected_record(&db, caller, &request, &response, original, reason);
        assert_eq!(
            handler
                .installed_patch_basis(proposal["coglet"].as_str().unwrap(), reader)
                .await
                .unwrap()
                .applied(),
            original
        );
        controls
            .push(json!({"pointer":pointer,"request":request,"response":response,"audit":audit}));
    }
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(evidence).join(label);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("role-and-tamper.json"), serde_json::to_vec(&json!({
            "wrong_role":"fast_loop policy refused against enrolled application with complete Store contents unchanged",
            "controls":controls,"limitation":"report mutations prove integrity refusal, NOT genuine stale evidence or approval revocation"})).unwrap()).unwrap();
    }
}

/// Advance only this test-owned trusted source after the native evaluation. The
/// original Operator, monotonic high-water and sticky uncertainty are preserved.
/// The source is never reset and the same candidate is never retried afterward.
pub(super) fn stale_at_equality(clock: &NativeClock, authority: &OperatorAuthority) {
    let checked = authority.report().checked_at_ms;
    assert!(authority.reports().all(|r| r.checked_at_ms == checked));
    let now = checked.checked_add(10_000).unwrap();
    assert!(now > authority.now_ms().unwrap());
    clock.stale_at.store(now, Ordering::SeqCst);
    clock.fault.store(4, Ordering::SeqCst);
    assert_eq!(authority.now_ms().unwrap(), now);
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn terminal(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    request: &Value,
    authority: Arc<OperatorAuthority>,
    operator: &Operator,
    peer: &tokio::net::UnixStream,
    mode: u8,
    label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let overflow = mode == 6;
    if overflow {
        // Explicit retained allocator fault, NOT a forged receiver generation.
        // Leave the floor exhausted; no deletion, decrement or failed-candidate retry.
        assert_eq!(
            db.execute(
                "INSERT INTO promotion_signing_watermarks VALUES(?1,?2)",
                rusqlite::params![request["coglet"].as_str().unwrap(), u64::MAX.to_string()]
            )
            .unwrap(),
            1
        );
    }
    let before = super::admission_atomic::custody(&db);
    let encoded = coglet_proto::wire::encode(request).unwrap();
    let bytes = if request["op"] == "promote" {
        let basis = operator.installed_basis(peer, handler).await.unwrap();
        assert_eq!(basis.applied(), original);
        kernel
            .promotion_request_installed(caller.clone(), encoded, basis, authority.clone())
            .await
            .unwrap()
    } else {
        kernel
            .promotion_request(caller.clone(), encoded, authority.clone())
            .await
            .unwrap()
    };
    let response = coglet_proto::wire::decode(&bytes).unwrap();
    let reason = if overflow {
        "unavailable"
    } else {
        "permission_denied"
    };
    let audit = rejected_record(&db, caller, request, &response, original, reason);
    assert_eq!(
        handler
            .installed_patch_basis(request["coglet"].as_str().unwrap(), reader)
            .await
            .unwrap()
            .applied(),
        original
    );
    let after = super::admission_atomic::custody(&db);
    for ((table, old), (new_table, new)) in before.iter().zip(&after) {
        assert_eq!(table, new_table);
        let allowed = matches!(table.as_str(), "audit" | "promotion_receipts")
            || mode == 5
                && matches!(
                    table.as_str(),
                    "promotion_signing_watermarks"
                        | "promotion_signing_reservations"
                        | "promotion_installed_bases_v1"
                );
        if !allowed {
            assert_eq!(new, old, "terminal refusal changed retained {table}");
        }
    }
    assert_eq!(before.len(), after.len());
    for table in [
        "promotion_unsigned_intents_v1",
        "promotion_outbox",
        "promotion_dispatch_attempts",
        "promotion_dispatch_signing_v1",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    let reservations: i64 = db
        .query_row(
            "SELECT count(*) FROM promotion_signing_reservations",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        reservations,
        i64::from(mode == 5),
        "stale promote burns its one reservation; overflow and stale propose allocate none"
    );
    let bases: i64 = db
        .query_row(
            "SELECT count(*) FROM promotion_installed_bases_v1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bases, reservations);
    if mode == 5 {
        let (burned, reserved, installed): (String, String, String) = db.query_row(
            "SELECT w.generation,r.generation,b.generation FROM promotion_signing_watermarks w JOIN promotion_signing_reservations r ON r.target=w.target JOIN promotion_installed_bases_v1 b ON b.operation_id=r.operation_id WHERE r.request_id=?1",
            [request["correlation_id"].as_str().unwrap()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        let next = original["generation"]
            .as_u64()
            .unwrap()
            .checked_add(1)
            .unwrap()
            .to_string();
        assert_eq!(
            (burned, reserved, installed),
            (next.clone(), next.clone(), next)
        );
    } else if overflow {
        assert_eq!(
            db.query_row(
                "SELECT generation FROM promotion_signing_watermarks WHERE target=?1",
                [request["coglet"].as_str().unwrap()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            u64::MAX.to_string()
        );
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let reopened = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    assert_eq!(
        super::admission_atomic::custody(&reopened),
        super::admission_atomic::custody(&db)
    );
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(evidence).join(label);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("terminal-policy-control.json"), serde_json::to_vec(&json!({
            "request":request,"response":response,"audit":audit,"reports":authority.reports().collect::<Vec<_>>(),
            "observed_at_ms":authority.now_ms().unwrap(),"reservations":reservations,"receiver":original,
            "limitation":"test-owned original monotonic evidence source, NOT durable supervisor boot-epoch qualification; overflow floor is explicitly fault-injected"})).unwrap()).unwrap();
    }
    eprintln!(
        "native {label}: authentic unchanged reports, terminal policy refusal {reason}; original receiver unchanged; one evaluation, no signature or dispatch"
    );
}
