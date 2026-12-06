//! Joined ADR0019 Cartpole rejection: actual compiled execution/replay, original
//! authority, atomic rejected receipt, and exact unchanged local/receiver custody.
//! No remote Git publication or other five gates are claimed by this proof.
use super::*;
use coglet_hub::build::operator::{BuildScope, OperatorAuthority};
use coglet_hub::kernel::promotion::{GateAuthority, GateKind};
use coglet_runtime::InstalledPatchBasis;

type Custody = Vec<(String, Vec<Vec<String>>)>;

pub(super) fn basis_value(basis: &InstalledPatchBasis) -> Value {
    json!({"router":basis.router(),"device":basis.device(),"target":basis.target(),
        "reader":{"actor":basis.reader().actor,"ticket":basis.reader().ticket},"grant_generation":basis.grant_generation(),
        "delegation_generation":basis.delegation_generation(),"files":basis.files(),
        "tree":basis.tree(),"applied_generation":basis.applied_generation(),
        "receiver_high_water":basis.receiver_high_water(),"applied":basis.applied()})
}

fn unchanged_except_receipt(before: &Custody, after: &Custody) {
    assert_eq!(before.len(), after.len(), "no new custody table");
    for ((name, before), (after_name, after)) in before.iter().zip(after) {
        assert_eq!(name, after_name);
        if matches!(name.as_str(), "audit" | "promotion_receipts") {
            assert_eq!(after.len(), before.len() + 1, "one new {name} row");
            // Exact typed-row multiset inclusion: no same-count replacement or
            // mutation of a prior receipt/audit can hide behind the delta.
            let mut remaining = after.clone();
            for row in before {
                let index = remaining
                    .iter()
                    .position(|r| r == row)
                    .unwrap_or_else(|| panic!("existing {name} row changed"));
                remaining.remove(index);
            }
            assert_eq!(remaining.len(), 1);
        } else {
            // Avoid printing multi-megabyte native evidence in assertion output.
            assert!(
                before == after,
                "{name}: rejection changed retained custody"
            );
        }
    }
}

pub(super) fn native_evaluation(
    store: &Store,
    db: &rusqlite::Connection,
    scope: &BuildScope,
    proposal: &Value,
    authority: &OperatorAuthority,
    world: &str,
) -> Value {
    assert!(matches!(world, "gridbot" | "cartpole"));
    let passed = world == "gridbot";
    let rows: Vec<(String, Vec<u8>)> = db
        .prepare("SELECT id,report FROM optimizer_native_evaluations_v1")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 1, "one permanently burned native evaluation");
    assert_eq!(
        format!("optimizer-native:{}", rows[0].0),
        authority.report().evidence_ref
    );
    let retained = coglet_proto::wire::decode(&rows[0].1).unwrap();
    assert_eq!(retained["scope"], json!(scope));
    assert_eq!(retained["report"], json!(authority.report()));
    assert_eq!(retained["reports"], proposal["gates"]);
    let binding = GateBinding {
        coglet: scope.coglet.clone(),
        repo: scope.repo.clone(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        wasm_sha256: scope.wasm_sha256.clone(),
    };
    let reports: Vec<_> = authority.reports().collect();
    assert_eq!(reports.len(), 2);
    for (kind, status) in [
        (
            GateKind::HeadlessGame,
            if passed { "passed" } else { "rejected" },
        ),
        (GateKind::JournalReplay, "passed"),
    ] {
        let matching: Vec<_> = reports.iter().filter(|r| r.kind == kind).collect();
        assert_eq!(matching.len(), 1);
        let report = matching[0];
        assert_eq!(report.status, status);
        assert_eq!(report.suite, "native-world-v1");
        assert_eq!(report.checked_at_ms, authority.report().checked_at_ms);
        assert_eq!(report.evidence_ref, authority.report().evidence_ref);
        authority.verify(report, &binding).unwrap();
    }
    let acquisition = &retained["acquisition"];
    let result = &acquisition["result"];
    for (field, expected) in [
        ("world", json!(world)),
        ("seed", json!(42)),
        ("max_steps", json!(16)),
        ("minimum_actions", json!(if passed { 1 } else { 17 })),
        ("passed", json!(passed)),
        (
            "failure",
            if passed {
                Value::Null
            } else {
                json!("minimum_actions")
            },
        ),
        ("independent_guest_reexecution", json!(true)),
        ("code_tree", json!(scope.candidate)),
        ("coglet", json!(scope.coglet)),
        ("manifest_sha256", json!(scope.manifest_sha256)),
        ("rewritten_sha256", json!(scope.wasm_sha256)),
    ] {
        assert_eq!(result[field], expected, "actual native result {field}");
    }
    let actions = result["action_count"].as_u64().unwrap();
    if passed {
        assert!((1..=16).contains(&actions));
    } else {
        assert_eq!(actions, 16);
    }
    // These are unconditional assertions, not gated on evidence-output options.
    for field in ["request_sha256", "report_sha256", "archive_sha256"] {
        let digest = acquisition[field].as_str().unwrap();
        let bytes = store.build_evidence(digest).unwrap().unwrap();
        assert_eq!(hash(&bytes), digest);
        if field == "report_sha256" {
            let report: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(report["result"], *result);
            assert_eq!(report["request_sha256"], acquisition["request_sha256"]);
            assert_eq!(report["archive_sha256"], acquisition["archive_sha256"]);
        }
    }
    retained
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn prove(
    kernel: &Kernel,
    root: &Path,
    receiver_root: &Path,
    hub: iroh::PublicKey,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    scope: &BuildScope,
    store: &Store,
    authority: Arc<OperatorAuthority>,
    candidate: Candidate,
    boundary: &Arc<CrashBoundary>,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let receiver = rusqlite::Connection::open(receiver_root.join("device.db")).unwrap();
    let native = native_evaluation(store, &db, scope, proposal, &authority, "cartpole");
    let state: (String, Option<String>, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state WHERE target=?1",
            [&scope.coglet],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        state.0,
        original["generation"].as_u64().unwrap().to_string()
    );
    assert_eq!(state.1.as_deref(), original["commit"].as_str());
    let reservations: i64 = db
        .query_row(
            "SELECT count(*) FROM promotion_signing_reservations",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reservations, 0, "no native promotion signing reservation");
    let before_hub = admission_atomic::custody(&db);
    let before_receiver = admission_atomic::custody(&receiver);
    let basis = handler
        .installed_patch_basis(&scope.coglet, reader)
        .await
        .unwrap();
    assert_eq!(basis.applied(), original);
    let before_basis = basis_value(&basis);
    let before_requests = boundary.requests.lock().unwrap().clone();
    let request = coglet_proto::wire::encode(proposal).unwrap();
    let response = kernel
        .promotion_request(caller.clone(), request.clone(), authority.clone())
        .await
        .unwrap();
    let reply = coglet_proto::wire::decode(&response).unwrap();
    // Preserve the original native result and response BEFORE proof assertions.
    retain_evidence(
        "cartpole",
        store,
        &db,
        proposal,
        Some(&reply),
        &authority.report().evidence_ref,
    );
    let audit = policy_controls::rejected_record(
        &db,
        caller,
        proposal,
        &reply,
        original,
        "permission_denied",
    );
    // Refused admission retains the installed policy revision but no proposal.
    // The input receipt, not invented rejected audit evidence_refs, binds gates.
    assert_eq!(audit["proposal_id"], Value::Null);
    assert_eq!(audit["policy_revision"], scope.policy_revision);
    let (input, context, retained_response): (Vec<u8>, String, Vec<u8>) = db.query_row(
        "SELECT input,context,response FROM promotion_receipts WHERE actor=?1 AND target=?2 AND id=?3",
        rusqlite::params![caller.actor,scope.coglet,proposal["correlation_id"].as_str().unwrap()],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(input, request);
    assert_eq!(retained_response, response);
    assert_eq!(
        serde_json::from_str::<Value>(&context).unwrap(),
        json!(caller)
    );
    let decisions: i64 = db.query_row(
        "SELECT count(*) FROM audit WHERE json_extract(record,'$.correlation_id')=?1 AND json_extract(record,'$.operation')='propose'",
        [proposal["correlation_id"].as_str().unwrap()], |r|r.get(0)).unwrap();
    assert_eq!(decisions, 1);
    let after_hub = admission_atomic::custody(&db);
    unchanged_except_receipt(&before_hub, &after_hub);
    assert!(
        admission_atomic::custody(&receiver) == before_receiver,
        "receiver SQL unchanged"
    );
    let after_basis = handler
        .installed_patch_basis(&scope.coglet, reader)
        .await
        .unwrap();
    assert_eq!(basis_value(&after_basis), before_basis);
    assert_eq!(
        *boundary.requests.lock().unwrap(),
        before_requests,
        "no native dispatch"
    );
    assert!(
        authority.qualify_installed(candidate).is_err(),
        "failed world cannot qualify installed signing"
    );
    // Connection reopen and receipt-only reconciliation use the ORIGINAL live
    // authority. Neither reexecution nor reconstructed authority is permitted.
    let reopened = Kernel::open(root, hub, Arc::new(|| Some(NOW))).unwrap();
    let replay = reopened
        .promotion_request(caller.clone(), request, authority.clone())
        .await
        .unwrap();
    assert_eq!(
        replay, response,
        "byte-exact rejected receipt after sole-Store reopen"
    );
    assert!(
        admission_atomic::custody(&db) == after_hub,
        "receipt replay has no write delta"
    );
    assert!(admission_atomic::custody(&receiver) == before_receiver);
    assert_eq!(
        basis_value(
            &handler
                .installed_patch_basis(&scope.coglet, reader)
                .await
                .unwrap()
        ),
        before_basis
    );
    assert_eq!(*boundary.requests.lock().unwrap(), before_requests);
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(evidence).join("cartpole");
        std::fs::create_dir_all(&directory).unwrap();
        let inventory = |custody: &Custody| {
            custody.iter().map(|(name, rows)|
            json!({"table":name,"rows":rows.len(),"sha256":hash(&serde_json::to_vec(rows).unwrap())})).collect::<Vec<_>>()
        };
        std::fs::write(directory.join("joined-rejection.json"), serde_json::to_vec(&json!({
            "gate":"cartpole_candidate_rejects_failed_evaluation","native":native,
            "request":proposal,"response":reply,"audit":audit,"basis":before_basis,
            "hub_before":inventory(&before_hub),"hub_after":inventory(&after_hub),
            "receiver":inventory(&before_receiver),"dispatch_requests":before_requests,
            "limitation":"local Store/ref and actual installed receiver; no remote Git publication, process crash, other five gates or qualified freeze"})).unwrap()).unwrap();
    }
    eprintln!(
        "joined Cartpole rejection: one compiled native attempt; behavioral minimum_actions rejection and independent replay pass; exact audited receipt; only audit+receipt change; receiver/local refs/allocator/signing/dispatch unchanged"
    );
}

#[test]
fn rejection_delta_rejects_changed_existing_receipt_and_other_custody() {
    let before = vec![
        ("audit".into(), vec![vec!["old".into()]]),
        ("promotion_receipts".into(), vec![vec!["receipt".into()]]),
        ("promotion_state".into(), vec![vec!["live".into()]]),
    ];
    let mut after = before.clone();
    after[0].1.push(vec!["new".into()]);
    after[1].1.push(vec!["rejected".into()]);
    unchanged_except_receipt(&before, &after);
    for (table, row) in [(0, 0), (1, 0), (2, 0)] {
        let mut changed = after.clone();
        changed[table].1[row] = vec!["mutated".into()];
        assert!(std::panic::catch_unwind(|| unchanged_except_receipt(&before, &changed)).is_err());
    }
}
