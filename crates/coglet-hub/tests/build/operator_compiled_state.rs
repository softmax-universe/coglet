//! Genuine compiled V1/V2 private-state incompatibility. Disposable native
//! execution pairings, NOT an installed rollback or production semantic reviewer.
use super::*;
use coglet_hub::build::operator::{PrivateStateDecision, PrivateStateReview, RetainedRestorePin};

fn setup(files: &std::collections::BTreeMap<String, String>, data: Option<&str>) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    setup["manifest"] = manifest.clone();
    setup["initial_files"] = json!(
        files
            .iter()
            .map(|(p, b)| (format!("/code/{p}"), b.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    );
    if let Some(data) = data {
        setup["initial_files"]["/data/pilot-state"] = json!(data);
    }
    setup["inputs"]["coglet"] = manifest["id"].clone();
    setup["inputs"]["budgets"] = manifest["budgets"].clone();
    setup["inputs"]["grants"] = manifest["required_capabilities"].clone();
    setup["inputs"]["seed"] = json!(42);
    setup["inputs"]["events"][0]["kind"] = json!("sim.gridbot_state");
    setup["inputs"]["events"][0]["payload"] =
        json!({"x":0,"y":0,"goal_x":1,"goal_y":0,"done":false});
    setup["native_schedule"] = json!({"trace_id":setup["inputs"]["trace_id"],"seed":42,"runtime_bytes":8388608,"stack_bytes":65536});
    setup
}
fn pairing(
    directory: &std::path::Path,
    name: &str,
    files: &std::collections::BTreeMap<String, String>,
    prior: Option<&str>,
) -> Value {
    let setup = setup(files, prior);
    let wasm = hex::decode(&files["bin/step.wasm"]).unwrap();
    let mut runtime = coglet_runtime::Runtime::from_fixture(&setup).unwrap();
    let mut engine =
        coglet_runtime::NativeEngine::new(wasm, &setup["manifest"]["budgets"], 8388608, 65536)
            .unwrap();
    let result = runtime.step(&setup["inputs"], &mut engine).unwrap();
    fs::write(
        directory.join(format!("{name}.json")),
        serde_json::to_vec(&json!({"setup":setup,"result":result})).unwrap(),
    )
    .unwrap();
    assert_eq!(
        result["journal"]["engine"]["policy"],
        "wamr-2.4.3-fast-cumulative-v1"
    );
    assert!(
        result["journal"]["engine"]["build"]
            .as_str()
            .unwrap()
            .ends_with("+cumulative-v1")
    );
    assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(
        result["journal"]["input_files"]["/code/bin/step.wasm"],
        files["bin/step.wasm"]
    );
    assert_eq!(
        result["journal"]["output_files"]["/code/bin/step.wasm"],
        files["bin/step.wasm"]
    );
    result
}
fn state(result: &Value) -> &str {
    result["journal"]["output_files"]["/data/pilot-state"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn native_compiled_state_pair_refuses_forward_and_independent_reverse_review() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("COGLET_STATE_REVIEW_EVIDENCE")
            .expect("owned state evidence directory required"),
    )
    .join("compiled-incompatible-pair");
    fs::create_dir(&directory).unwrap(); // unique attempt; never overwrite a previous result
    let target = format!("coglet:{}", iroh::SecretKey::generate().public());
    let device = iroh::SecretKey::generate().public().to_string();
    let revision = "a3".repeat(16);
    let (v1, _v1_protected) = native::live_build_state_variant("gridbot", &target, &device, 1);
    let retained = v1.builder.compile(&v1.request).unwrap();
    let retained_files = retained.code_files().unwrap();
    let retained_tree = coglet_proto::manage_patch::code_tree_hash(&retained_files).unwrap();
    let (v2, _v2_protected) = native::live_build_state_variant("gridbot", &target, &device, 2);
    let candidate = v2.builder.compile(&v2.request).unwrap();
    let candidate_files = candidate.code_files().unwrap();
    let qualified = candidate
        .optimizer_build("repo:game", Some(retained_tree.clone()), &revision)
        .unwrap();
    let scope = qualified.scope().clone();
    for (label, build) in [("v1", &v1), ("v2", &v2)] {
        let dest = directory.join(label);
        fs::create_dir(&dest).unwrap();
        for name in [
            "pilot.rs",
            "bounded_state.rs",
            "pilot-rustc.txt",
            "pilot-recipe.json",
            "guest.wat",
            "manifest.json",
        ] {
            fs::copy(build.dir.path().join(name), dest.join(name)).unwrap();
        }
    }
    fs::write(
        directory.join("builds.json"),
        serde_json::to_vec(&json!({"forward_scope":scope,"retained_tree":retained_tree,
        "retained_files":retained_files,"candidate_files":candidate_files}))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        retained_files["manifest.json"], candidate_files["manifest.json"],
        "same grants and budgets"
    );
    assert_ne!(
        retained_files["bin/step.wasm"], candidate_files["bin/step.wasm"],
        "two distinct actual compiled executables"
    );
    let initial = pairing(&directory, "v1-initial", &retained_files, None);
    assert_eq!(initial["journal"]["status"], "committed", "{initial}");
    let v1_on_v1 = pairing(
        &directory,
        "v1-on-v1",
        &retained_files,
        Some(state(&initial)),
    );
    let v2_on_v1 = pairing(
        &directory,
        "v2-on-v1",
        &candidate_files,
        Some(state(&initial)),
    );
    let v2_on_v2 = pairing(
        &directory,
        "v2-on-v2",
        &candidate_files,
        Some(state(&v2_on_v1)),
    );
    let v1_on_v2 = pairing(
        &directory,
        "v1-on-v2",
        &retained_files,
        Some(state(&v2_on_v1)),
    );
    for result in [&v1_on_v1, &v2_on_v1, &v2_on_v2] {
        assert_eq!(result["journal"]["status"], "committed", "{result}");
        assert_eq!(result["journal"]["actions"].as_array().unwrap().len(), 1);
    }
    let committed = hex::decode(state(&v2_on_v1)).unwrap();
    assert_eq!(committed.len(), 9);
    assert_eq!(committed[0], 2);
    assert_eq!(u64::from_le_bytes(committed[1..].try_into().unwrap()), 2);
    assert_eq!(v1_on_v2["journal"]["status"], "aborted", "{v1_on_v2}");
    assert_eq!(
        state(&v1_on_v2),
        state(&v2_on_v1),
        "reverse abort cannot undo candidate data"
    );
    assert_eq!(v1_on_v2["journal"]["actions"], json!([]));
    assert_eq!(v1_on_v2["journal"]["failure"]["kind"], "guest_return");
    assert_eq!(
        v1_on_v2["journal"]["failure"]["error"]["message"],
        "GuestReturn(1)"
    );
    assert_eq!(
        v1_on_v2["journal"]["input_files"],
        v1_on_v2["journal"]["output_files"]
    );
    assert_eq!(
        v1_on_v2["journal"]["input_hash"],
        v1_on_v2["journal"]["output_hash"]
    );

    // An explicit protected review now cites ACTUAL native pairing bytes, not a
    // negative enum with no incompatible program behind it. The reviewer remains
    // a trusted test embedding, not a generic automatic semantic-analysis engine.
    let matrix = json!({"v1_initial":initial,"v1_on_v1":v1_on_v1,"v2_on_v1":v2_on_v1,"v2_on_v2":v2_on_v2,"v1_on_v2":v1_on_v2});
    let evidence_ref = format!(
        "native-state-pair:{}",
        hash(&serde_json::to_vec(&matrix).unwrap())
    );
    let review = PrivateStateReview {
        scope: scope.clone(),
        evidence_ref: evidence_ref.clone(),
        decision: PrivateStateDecision::RequiresDataUndo,
    };
    fs::write(
        directory.join("pair-review.json"),
        serde_json::to_vec(&review).unwrap(),
    )
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("kernel.db");
    let mut store = Store::open(&database).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock =
        coglet_hub::kernel::promotion::SupervisorEvidenceSession::begin(&mut store).unwrap();
    let expires_at_ms = clock.now_ms().unwrap().checked_add(60_000).unwrap();
    let world = suite(deployment(), "gridbot", 1);
    let uid = unsafe { libc::geteuid() };
    let actor = format!("hub:{}", iroh::SecretKey::generate().public());
    let operator = Operator::new_with_supervisor_clock(
        OperatorPin {
            uid,
            actor: actor.clone(),
            scope: scope.clone(),
            state_preservation: Some(review),
            replay: world.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        &clock,
    )
    .unwrap();
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    let authority = operator
        .evaluate_world(&mut store, &peer, qualified, world, None)
        .unwrap();
    let db = rusqlite::Connection::open(&database).unwrap();
    let raw: Vec<u8> = db
        .query_row(
            "SELECT report FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    fs::write(directory.join("evaluation.cbor"), &raw).unwrap();
    let mut query = db
        .prepare("SELECT sha256,bytes FROM build_evidence")
        .unwrap();
    let blobs = directory.join("blobs");
    fs::create_dir(&blobs).unwrap();
    for row in query
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .unwrap()
    {
        let (digest, bytes) = row.unwrap();
        assert_eq!(hash(&bytes), digest);
        fs::write(blobs.join(digest), bytes).unwrap();
    }
    let binding = GateBinding {
        coglet: scope.coglet.clone(),
        repo: scope.repo.clone(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        wasm_sha256: scope.wasm_sha256.clone(),
    };
    let built = authority.built_candidate(&binding).unwrap();
    for report in authority.reports() {
        assert_eq!(report.status, "passed");
        authority.verify(report, &binding).unwrap();
    }
    assert_eq!(authority.reports().count(), 2);
    assert!(matches!(
        authority.compatibility(&binding, &built),
        Err(coglet_hub::Error::Denied)
    ));
    assert!(authority.qualify_installed(candidate).is_err());
    let reverse = retained
        .optimizer_build("repo:game", Some(scope.candidate.clone()), &revision)
        .unwrap();
    let reverse_scope = reverse.scope().clone();
    assert_eq!(reverse_scope.candidate, retained_tree);
    assert_ne!(reverse_scope, scope);
    let reverse_review = PrivateStateReview {
        scope: reverse_scope.clone(),
        evidence_ref: format!("{evidence_ref}:reverse-v2-to-v1"),
        decision: PrivateStateDecision::RequiresDataUndo,
    };
    fs::write(
        directory.join("reverse-review.json"),
        serde_json::to_vec(&reverse_review).unwrap(),
    )
    .unwrap();
    let refused = operator.retained_restore_authority(
        &store,
        &peer,
        RetainedRestorePin {
            uid,
            actor,
            scope: reverse_scope,
            state_preservation: Some(reverse_review),
            ticket: None,
            epoch: 1,
            expires_at_ms,
        },
        reverse,
    );
    assert!(matches!(refused, Err(coglet_hub::Error::Denied)));
    assert_eq!(
        db.query_row(
            "SELECT report FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get::<_, Vec<u8>>(0)
        )
        .unwrap(),
        raw,
        "no reevaluation/review replacement"
    );
    fs::write(directory.join("refusal.json"),serde_json::to_vec(&json!({"forward_compatibility":"denied","installed_qualification":"denied","reverse_authority":"denied",
        "native_world_and_replay":"passed","matrix_sha256":evidence_ref,"limitation":"actual compiled semantic incompatibility under disposable Runtime fixtures and protected local review; no installed activation/rollback, Kernel LKG selection or six-gate proof"})).unwrap()).unwrap();
    drop(authority);
    drop(operator);
    clock.finish(&mut store).unwrap();
}
