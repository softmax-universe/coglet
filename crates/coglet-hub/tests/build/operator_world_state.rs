//! Actual compiled protected-world/replay controls for explicit review refusal.
//! Negative reviewer assertions are fixtures, NOT an incompatible-state program
//! or the six joined ADR0019 native acceptance gates.
use super::*;
use coglet_hub::build::operator::{PrivateStateDecision, PrivateStateReview};

#[tokio::test]
async fn native_world_pass_cannot_replace_missing_uncertain_or_undo_state_review() {
    let evidence = std::path::PathBuf::from(
        std::env::var_os("COGLET_STATE_REVIEW_EVIDENCE")
            .expect("owned raw native state-review evidence directory required"),
    );
    assert!(evidence.is_absolute() && evidence.is_dir());
    for mode in ["missing", "uncertain", "requires-undo"] {
        // Distinct random target/build/Store and one native attempt each. Never
        // re-evaluate a refused candidate or attach a repaired review afterward.
        let root = tempfile::tempdir().unwrap();
        let case = evidence.join(mode);
        fs::create_dir(&case).unwrap();
        let coglet = format!("coglet:{}", iroh::SecretKey::generate().public());
        let device = iroh::SecretKey::generate().public().to_string();
        let (f, _protected) = native::live_build("gridbot", &coglet, &device);
        let candidate = f.builder.compile(&f.request).unwrap();
        let q = candidate
            .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
            .unwrap();
        let scope = q.scope().clone();
        let database = root.path().join("kernel.db");
        let mut store = Store::open(&database).unwrap();
        let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
        let clock =
            coglet_hub::kernel::promotion::SupervisorEvidenceSession::begin(&mut store).unwrap();
        let suite = suite(deployment(), "gridbot", 1);
        let state_preservation = match mode {
            "missing" => None,
            _ => Some(PrivateStateReview {
                scope: scope.clone(),
                evidence_ref: format!("fixture:explicit-negative-state-review:{mode}"),
                decision: if mode == "uncertain" {
                    PrivateStateDecision::Uncertain
                } else {
                    PrivateStateDecision::RequiresDataUndo
                },
            }),
        };
        let expected = serde_json::to_value(&state_preservation).unwrap();
        let pin = OperatorPin {
            uid: unsafe { libc::geteuid() },
            actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
            scope: scope.clone(),
            state_preservation,
            replay: suite.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: clock.now_ms().unwrap().checked_add(60_000).unwrap(),
        };
        // Raw source/code/compiler/recipe identity before native evaluation can
        // fail. Never manufacture unavailable artifacts after an unwind.
        fs::write(
            case.join("code-files.json"),
            serde_json::to_vec(q.files()).unwrap(),
        )
        .unwrap();
        fs::write(case.join("scope.json"), serde_json::to_vec(&scope).unwrap()).unwrap();
        fs::write(
            case.join("protected-review.json"),
            serde_json::to_vec(&expected).unwrap(),
        )
        .unwrap();
        for name in [
            "pilot.rs",
            "pilot-rustc.txt",
            "pilot-recipe.json",
            "guest.wat",
            "manifest.json",
        ] {
            fs::copy(f.dir.path().join(name), case.join(name)).unwrap();
        }
        let operator = Operator::new_with_supervisor_clock(
            pin,
            ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
            epoch,
            &clock,
        )
        .unwrap();
        let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
        let result = operator.evaluate_world(&mut store, &peer, q, suite, None);
        fs::write(
            case.join("evaluation-result.txt"),
            match &result {
                Ok(_) => "authority returned".to_owned(),
                Err(error) => format!("evaluation refused: {error:?}"),
            },
        )
        .unwrap();
        let db = rusqlite::Connection::open(&database).unwrap();
        // Capture original immutable evidence and audit before any assertions.
        let raw: Option<Vec<u8>> = db
            .query_row(
                "SELECT report FROM optimizer_native_evaluations_v1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if let Some(raw) = &raw {
            fs::write(case.join("evaluation.cbor"), raw).unwrap();
            let mut statement = db
                .prepare("SELECT sha256,bytes FROM build_evidence")
                .unwrap();
            let rows = statement
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                })
                .unwrap();
            let blobs = case.join("blobs");
            fs::create_dir(&blobs).unwrap();
            for row in rows {
                let (digest, bytes) = row.unwrap();
                fs::write(blobs.join(digest), bytes).unwrap();
            }
        }
        let audits: Vec<String> = db
            .prepare("SELECT record FROM audit ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        fs::write(
            case.join("audit.json"),
            serde_json::to_vec(&audits).unwrap(),
        )
        .unwrap();

        let authority = result.unwrap();
        let record = coglet_proto::wire::decode(raw.as_ref().unwrap()).unwrap();
        assert_eq!(record["private_state_review"], expected);
        assert_eq!(authority.report().status, "passed");
        assert_eq!(
            authority.reports().count(),
            2,
            "same actual world and independent journal replay"
        );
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
            authority.verify(report, &binding).unwrap();
        }
        assert!(authority.compatibility(&binding, &built).is_err());
        assert!(authority.qualify_installed(candidate).is_err());
        let after: Vec<u8> = db
            .query_row(
                "SELECT report FROM optimizer_native_evaluations_v1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw.unwrap(), after, "no report refresh/re-evaluation");
        fs::write(
            case.join("refusal.json"),
            serde_json::to_vec(&json!({
                "mode":mode,"native_world":"passed","independent_replay":"passed",
                "compatibility":"refused","installed_qualification":"refused",
                "production_semantic_review":false,"installed_activation":false,
            }))
            .unwrap(),
        )
        .unwrap();
        drop(authority);
        drop(operator);
        clock.finish(&mut store).unwrap();
        fs::write(
            case.join("retired.txt"),
            "original OS evidence source retired successfully",
        )
        .unwrap();
    }
}
