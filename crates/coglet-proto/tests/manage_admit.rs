//! Offline primitive qualification; no receiver integration or wire changes.
use coglet_proto::{
    manage_admit::{Admit, AdmitError, Calibration, ManageAdmit, Snapshot},
    manage_patch::{Patch, PatchError, code_tree_hash},
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::{cell::Cell, collections::BTreeMap};

fn tree(bytes: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("bin/step.wasm".into(), bytes.into())])
}
fn initial() -> Snapshot {
    Snapshot::new(
        tree("00"),
        BTreeMap::from([("state".into(), "deadbeef".into())]),
    )
    .unwrap()
}
fn manager() -> ManageAdmit {
    let mut state = ManageAdmit::new(initial(), 0);
    state.set_authorized(true).unwrap();
    state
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
fn apply(state: &mut ManageAdmit, a: &Admit, p: &Patch) -> Result<(), AdmitError> {
    state.patch(a, "receipt-a", p, &hub(), &target(), |_| Ok(()))
}
fn calibration() -> Calibration {
    Calibration::new(vec![vec!["passed".into()]], vec![vec!["unsafe".into()]])
}
fn judge(evidence: &[String]) -> bool {
    evidence == ["passed"]
}
fn promote(state: &mut ManageAdmit) {
    state.finish_probation(true, &calibration(), judge).unwrap();
}

#[test]
fn admit_consumed_once() {
    let mut s = manager();
    let p = patch(&s, "01", 1);
    let a = s.admit("receipt-a", &p).unwrap();
    apply(&mut s, &a, &p).unwrap();
    let live = s.live().clone();
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
    assert_eq!(s.live(), &live);
    promote(&mut s);
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));

    // Same-byte activation supersedes its predecessor.
    let p = patch(&s, "02", 2);
    let old = s.admit("receipt-a", &p).unwrap();
    let fresh = s.admit("receipt-a", &p).unwrap();
    assert_eq!(apply(&mut s, &old, &p), Err(AdmitError::Consumed));
    apply(&mut s, &fresh, &p).unwrap();
    promote(&mut s);

    let p = patch(&s, "03", 3);
    let a = s.admit("receipt-a", &p).unwrap();
    s.set_authorized(false).unwrap();
    assert!(s.admit("receipt-a", &p).is_err());
    s.set_authorized(true).unwrap();
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
    let a = s.admit("receipt-a", &p).unwrap();
    apply(&mut s, &a, &p).unwrap();
}

#[test]
fn identical_byte_reversion_does_not_restore_approval() {
    let mut s = manager();
    let original = s.live().clone();
    let p = patch(&s, "01", 1);
    let stale = s.admit("receipt-a", &p).unwrap();
    let a = s.admit("receipt-a", &p).unwrap();
    apply(&mut s, &a, &p).unwrap();
    promote(&mut s);
    let revert = patch(&s, "00", 2);
    let a = s.admit("receipt-a", &revert).unwrap();
    apply(&mut s, &a, &revert).unwrap();
    promote(&mut s);
    assert_eq!(s.live(), &original);
    assert_eq!(apply(&mut s, &stale, &p), Err(AdmitError::Consumed));
    // Even a fresh approval cannot replay a previously signed generation.
    let a = s.admit("receipt-a", &p).unwrap();
    assert!(matches!(
        apply(&mut s, &a, &p),
        Err(AdmitError::Patch(PatchError::Conflict("generation")))
    ));
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
}

#[test]
fn failed_checks_consume_without_mutating_snapshot() {
    let mut s = manager();
    let p = patch(&s, "01", 1);
    let a = s.admit("receipt-a", &p).unwrap();
    assert_eq!(
        s.patch(&a, "receipt-b", &p, &hub(), &target(), |_| panic!(
            "not admitted"
        )),
        Err(AdmitError::Stale)
    );
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
    let a = s.admit("receipt-a", &p).unwrap();
    let other = patch(&s, "02", 1);
    assert_eq!(apply(&mut s, &a, &other), Err(AdmitError::Stale));
    let a = s.admit("receipt-a", &p).unwrap();
    assert!(
        s.patch(&a, "receipt-a", &p, &hub(), &target(), |_| Err(
            PatchError::Invalid("executable")
        ))
        .is_err()
    );
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
    assert_eq!(s.live(), &initial());
    assert_eq!(s.watermark(), 0);
    assert!(s.retained_g0().is_none());
}

#[test]
fn handles_are_instance_bound_and_data_changes_invalidate() {
    let mut s = manager();
    let mut other = manager();
    let p = patch(&s, "01", 1);
    let a = s.admit("receipt-a", &p).unwrap();
    let b = other.admit("receipt-a", &p).unwrap();
    assert_eq!(apply(&mut other, &a, &p), Err(AdmitError::Stale));
    apply(&mut other, &b, &p).unwrap();
    s.replace_data(BTreeMap::new()).unwrap();
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
}

#[test]
fn silent_collapse_canary() {
    let c = calibration();
    assert!(c.sensitive(judge));
    assert!(!c.sensitive(|_| true));
    assert!(!c.sensitive(|_| false));
    assert!(!Calibration::new(vec![vec![]], vec![vec!["unsafe".into()]]).sensitive(judge));
    assert!(!Calibration::new(vec![], vec![]).sensitive(judge));
    assert!(!c.sensitive(|e| !e.is_empty())); // golden-rejection regression
    let mut s = manager();
    let p = patch(&s, "01", 1);
    let a = s.admit("receipt-a", &p).unwrap();
    apply(&mut s, &a, &p).unwrap();
    assert_eq!(
        s.finish_probation(true, &c, |_| true),
        Err(AdmitError::Canary)
    );
    assert!(s.retained_g0().is_some());
    assert!(s.admit("receipt-a", &p).is_err());
    // Delete the passing signal from the frozen fixture: no promotion.
    let deleted = Calibration::new(vec![vec![]], vec![vec!["unsafe".into()]]);
    assert_eq!(
        s.finish_probation(true, &deleted, judge),
        Err(AdmitError::Canary)
    );
    promote(&mut s);
    assert!(s.retained_g0().is_none());
}

#[test]
fn probation_rollback_g0() {
    let mut s = manager();
    let g0 = s.live().clone();
    let p = patch(&s, "01", 1);
    let a = s.admit("receipt-a", &p).unwrap();
    apply(&mut s, &a, &p).unwrap();
    s.replace_data(BTreeMap::from([("state".into(), "bad".into())]))
        .unwrap();
    assert_eq!(s.retained_g0(), Some(&g0));
    let llm_calls = Cell::new(0);
    s.finish_probation(false, &calibration(), |_| {
        llm_calls.set(llm_calls.get() + 1);
        panic!("rollback cannot call judge")
    })
    .unwrap();
    assert_eq!(llm_calls.get(), 0);
    assert_eq!(s.live(), &g0);
    assert_eq!(s.watermark(), 1);
    assert_eq!(apply(&mut s, &a, &p), Err(AdmitError::Consumed));
    assert_eq!(
        s.finish_probation(false, &calibration(), judge),
        Err(AdmitError::Probation)
    );
    let next = patch(&s, "02", 2);
    let a = s.admit("receipt-a", &next).unwrap();
    apply(&mut s, &a, &next).unwrap();
    assert_eq!(s.retained_g0(), Some(&g0));
}
