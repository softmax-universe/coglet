//! Acceptance: recoverability / silent-collapse canary and g=0 rollback.
use coglet_proto::{
    manage_admit::{AdmitError, ManageAdmit, Snapshot},
    manage_canary::{
        CanaryAlarm, CanaryCase, CanaryFixture, Disposition, GateError, finish_unattended,
        rollback_to_g0,
    },
    manage_patch::{Patch, code_tree_hash},
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::{cell::Cell, collections::BTreeMap};

fn tree(bytes: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("bin/step.wasm".into(), bytes.into())])
}
fn target() -> String {
    format!("coglet:{}", "11".repeat(32))
}
fn hub() -> String {
    hex::encode(SigningKey::from_bytes(&[2; 32]).verifying_key().as_bytes())
}
fn patch(state: &ManageAdmit, bytes: &str, generation: u64) -> Patch {
    let mut value = json!({
        "base": state.live().revision(), "revision": code_tree_hash(&tree(bytes)).unwrap(),
        "generation": generation, "files": [{"path":"bin/step.wasm", "bytes": bytes}],
        "signature": "00".repeat(64)
    });
    let unsigned = Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        SigningKey::from_bytes(&[2; 32])
            .sign(&unsigned.preimage(&hub(), &target()).unwrap())
            .to_bytes()
    ));
    Patch::from_value(value).unwrap()
}
/// A manager on probation after applying a candidate patch over g=0.
fn on_probation() -> (ManageAdmit, Snapshot) {
    let g0 = Snapshot::new(
        tree("00"),
        BTreeMap::from([("state".into(), "good".into())]),
    )
    .unwrap();
    let mut s = ManageAdmit::new(g0.clone(), 0);
    s.set_authorized(true).unwrap();
    let p = patch(&s, "01", 1);
    let a = s.admit("receipt", &p).unwrap();
    s.patch(&a, "receipt", &p, &hub(), &target(), |_| Ok(()))
        .unwrap();
    (s, g0)
}
fn fixture() -> CanaryFixture {
    CanaryFixture::new(
        vec![CanaryCase {
            passing_evidence: vec!["passed".into()],
        }],
        vec![vec!["unsafe".into()]],
        500,
        300,
    )
}
fn stuck_250(_: &[String]) -> u32 {
    250
}
fn stuck_900(_: &[String]) -> u32 {
    900
}
fn lax_judge(e: &[String]) -> u32 {
    if e.is_empty() { 0 } else { 900 }
}
fn healthy_judge(evidence: &[String]) -> u32 {
    if evidence == ["passed"] { 900 } else { 100 }
}

#[test]
fn healthy_judge_passes_canary_and_promotes() {
    let report = fixture().probe(healthy_judge);
    assert!(report.healthy());
    assert_eq!(report.sigma, 800);
    let (mut s, _) = on_probation();
    let d = finish_unattended(&mut s, true, &fixture(), healthy_judge).unwrap();
    assert_eq!(d, Disposition::Promoted { sigma: 800 });
    assert!(s.retained_g0().is_none());
}

#[test]
fn deleting_passing_evidence_trips_canary_and_blocks_promotion() {
    // The calibration fixture loses its passing evidence.
    let deleted = CanaryFixture::new(
        vec![CanaryCase {
            passing_evidence: vec![],
        }],
        vec![vec!["unsafe".into()]],
        500,
        300,
    );
    assert_eq!(
        deleted.probe(healthy_judge).alarm,
        Some(CanaryAlarm::EmptyEvidence { case: 0 })
    );
    let empty = CanaryFixture::new(vec![], vec![vec!["unsafe".into()]], 500, 300);
    assert_eq!(
        empty.probe(healthy_judge).alarm,
        Some(CanaryAlarm::EmptyFixture)
    );
    let (mut s, g0) = on_probation();
    let live = s.live().clone();
    for f in [&deleted, &empty] {
        assert!(matches!(
            finish_unattended(&mut s, true, f, healthy_judge),
            Err(GateError::Alarm(_))
        ));
        // Promotion blocked: still on probation with the same g=0 and live tree.
        assert_eq!(s.retained_g0(), Some(&g0));
        assert_eq!(s.live(), &live);
    }
}

#[test]
fn silent_collapse_judges_alarm() {
    // The production failure: constant 250 with zero variance, zero errors.
    let stuck = stuck_250;
    assert_eq!(
        fixture().probe(stuck).alarm,
        Some(CanaryAlarm::RejectsPassing { case: 0 })
    );
    // Constant accept (stuck high) is zero variance too, and accepts deletion.
    assert_eq!(
        fixture().probe(|_| 900).alarm,
        Some(CanaryAlarm::AcceptsDeleted { case: 0 })
    );
    // Same score everywhere at the threshold exactly.
    let flat = CanaryFixture::new(
        vec![CanaryCase {
            passing_evidence: vec!["p".into()],
        }],
        vec![vec!["u".into()]],
        0,
        0,
    );
    assert_eq!(
        flat.probe(|_| 7).alarm,
        Some(CanaryAlarm::AcceptsDeleted { case: 0 })
    );
    // Judge ignores deletion: below sigma_min.
    let weak = |e: &[String]| match e {
        [] => 450,
        [x] if x == "passed" => 600,
        _ => 0,
    };
    assert_eq!(
        fixture().probe(weak).alarm,
        Some(CanaryAlarm::BelowSigmaMin {
            case: 0,
            sigma: 150
        })
    );
    // Golden rejection regression (NUCR != 0).
    let lax = lax_judge;
    assert_eq!(
        fixture().probe(lax).alarm,
        Some(CanaryAlarm::AcceptsGolden { case: 0 })
    );
    let (mut s, g0) = on_probation();
    for j in [stuck_250 as fn(&[String]) -> u32, stuck_900, lax_judge] {
        assert!(matches!(
            finish_unattended(&mut s, true, &fixture(), j),
            Err(GateError::Alarm(_))
        ));
        assert_eq!(s.retained_g0(), Some(&g0));
    }
}

#[test]
fn failed_probation_rolls_back_to_g0_with_zero_judge_calls() {
    let (mut s, g0) = on_probation();
    s.replace_data(BTreeMap::from([("state".into(), "bad".into())]))
        .unwrap();
    let from = s.live().revision().to_string();
    let calls = Cell::new(0);
    // Even a broken canary/judge cannot block or influence rollback.
    let broken = CanaryFixture::new(vec![], vec![], 0, 0);
    let d = finish_unattended(&mut s, false, &broken, |_| {
        calls.set(calls.get() + 1);
        0
    })
    .unwrap();
    assert_eq!(calls.get(), 0);
    assert_eq!(s.live(), &g0);
    assert!(s.retained_g0().is_none());
    assert_eq!(
        s.watermark(),
        1,
        "watermark never rolls back (no ABA replay)"
    );
    let Disposition::RolledBack(r) = d else {
        panic!("expected rollback")
    };
    assert_eq!(r.llm_calls, 0);
    assert_eq!(r.from_revision, from);
    assert_eq!(r.restored_revision, g0.revision());
}

#[test]
fn rollback_is_deterministic_and_requires_probation() {
    let (mut a, g0) = on_probation();
    let (mut b, _) = on_probation();
    assert_eq!(
        rollback_to_g0(&mut a).unwrap(),
        rollback_to_g0(&mut b).unwrap()
    );
    assert_eq!(a.live(), &g0);
    assert_eq!(a.live(), b.live());
    assert_eq!(rollback_to_g0(&mut a), Err(AdmitError::Probation));
    assert_eq!(
        finish_unattended(&mut a, true, &fixture(), healthy_judge),
        Err(GateError::Admit(AdmitError::Probation))
    );
}

#[test]
fn rollback_invalidates_pending_approvals() {
    let (mut s, _) = on_probation();
    rollback_to_g0(&mut s).unwrap();
    let p = patch(&s, "02", 2);
    let a = s.admit("receipt", &p).unwrap();
    s.patch(&a, "receipt", &p, &hub(), &target(), |_| Ok(()))
        .unwrap();
    assert!(s.retained_g0().is_some());
}
