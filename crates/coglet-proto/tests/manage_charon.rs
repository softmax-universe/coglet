//! Host boundary qualification: mutations bypass the admission model entirely.
use coglet_proto::{
    manage_admit::AdmitError,
    manage_canary::{CanaryCase, CanaryFixture, Disposition},
    manage_charon::{CharonAdmit, HostTrees, ManageCharon},
    manage_patch::{Patch, PatchError, code_tree_hash},
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::{cell::Cell, collections::BTreeMap};

fn tree(bytes: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("bin/step.wasm".into(), bytes.into())])
}
fn initial() -> HostTrees {
    HostTrees {
        code: tree("00"),
        data: BTreeMap::from([("state".into(), "deadbeef".into())]),
    }
}
fn manager() -> ManageCharon {
    let mut state = ManageCharon::new(initial(), 0).unwrap();
    state.set_authorized(true).unwrap();
    state
}
fn target() -> String {
    format!("coglet:{}", "11".repeat(32))
}
fn hub() -> String {
    hex::encode(SigningKey::from_bytes(&[2; 32]).verifying_key().as_bytes())
}
fn patch(state: &ManageCharon) -> Patch {
    let mut value = json!({
        "base": code_tree_hash(&state.authoritative().code).unwrap(),
        "revision": code_tree_hash(&tree("01")).unwrap(),
        "generation": 1, "files": [{"path":"bin/step.wasm", "bytes":"01"}],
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
fn apply(s: &mut ManageCharon, a: CharonAdmit, p: &Patch) -> Result<(), AdmitError> {
    s.patch(a, "receipt-a", p, &hub(), &target(), |_| Ok(()))
}
fn fixture() -> CanaryFixture {
    CanaryFixture::new(
        vec![CanaryCase {
            passing_evidence: vec!["passed".into()],
        }],
        vec![vec!["unsafe".into()]],
        500,
        500,
    )
}

#[test]
fn out_of_band_data_mutation_rejects_stale_patch() {
    // Replacement, addition and deletion must all be detected. No call to
    // replace_data: the proposal model deliberately retains its original data.
    for data in [
        BTreeMap::from([("state".into(), "00".into())]),
        BTreeMap::from([
            ("state".into(), "deadbeef".into()),
            ("new".into(), "".into()),
        ]),
        BTreeMap::new(),
    ] {
        let mut s = manager();
        let p = patch(&s);
        let a = s.admit("receipt-a", &p).unwrap();
        s.authoritative_mut().data = data;
        let actual = s.authoritative().clone();
        assert_eq!(
            s.patch(a, "receipt-a", &p, &hub(), &target(), |_| panic!(
                "stale action reached verifier"
            )),
            Err(AdmitError::Stale)
        );
        assert_eq!(s.authoritative(), &actual);
        assert_eq!(s.watermark(), 0);
        assert!(s.retained_g0().is_none());
        assert!(matches!(s.admit("receipt-a", &p), Err(AdmitError::Stale)));
    }
}

#[test]
fn out_of_band_code_mutation_rejects_stale_patch() {
    for code in [
        tree("ff"),
        BTreeMap::new(),
        BTreeMap::from([
            ("bin/step.wasm".into(), "00".into()),
            ("extra".into(), "".into()),
        ]),
    ] {
        let mut s = manager();
        let p = patch(&s);
        let a = s.admit("receipt-a", &p).unwrap();
        s.authoritative_mut().code = code;
        let actual = s.authoritative().clone();
        assert_eq!(
            s.patch(a, "receipt-a", &p, &hub(), &target(), |_| panic!(
                "stale action reached verifier"
            )),
            Err(AdmitError::Stale)
        );
        assert_eq!(s.authoritative(), &actual);
        assert_eq!(s.watermark(), 0);
        assert!(s.retained_g0().is_none());
    }
}

#[test]
fn unchanged_state_admits() {
    let mut s = manager();
    let p = patch(&s);
    let a = s.admit("receipt-a", &p).unwrap();
    let calls = Cell::new(0);
    s.patch(a, "receipt-a", &p, &hub(), &target(), |candidate| {
        calls.set(calls.get() + 1);
        assert_eq!(candidate, &tree("01"));
        Ok(())
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(s.authoritative().code, tree("01"));
    assert_eq!(s.authoritative().data, initial().data);
    assert_eq!(s.watermark(), 1);
    assert_eq!(s.retained_g0().unwrap().code(), &initial().code);
    assert_eq!(s.retained_g0().unwrap().data(), &initial().data);
    let result = s
        .finish_unattended(true, &fixture(), |e| if e == ["passed"] { 1000 } else { 0 })
        .unwrap();
    assert!(matches!(result, Disposition::Promoted { .. }));
    assert!(s.retained_g0().is_none());
}

#[test]
fn invalid_authoritative_code_fails_closed() {
    let mut s = manager();
    let p = patch(&s);
    let a = s.admit("receipt-a", &p).unwrap();
    s.authoritative_mut()
        .code
        .insert("bad".into(), "not hex".into());
    let actual = s.authoritative().clone();
    assert!(matches!(apply(&mut s, a, &p), Err(AdmitError::Patch(_))));
    assert_eq!(s.authoritative(), &actual);
    assert_eq!(s.watermark(), 0);
}

#[test]
fn authority_exact_bytes_and_instance_binding_remain_enforced() {
    let mut s = manager();
    let mut other = manager();
    let p = patch(&s);
    let a = s.admit("receipt-a", &p).unwrap();
    assert_eq!(apply(&mut other, a, &p), Err(AdmitError::Stale));
    let a = s.admit("receipt-a", &p).unwrap();
    s.set_authorized(false).unwrap();
    s.set_authorized(true).unwrap();
    assert_eq!(apply(&mut s, a, &p), Err(AdmitError::Consumed));
    let a = s.admit("receipt-a", &p).unwrap();
    assert_eq!(
        s.patch(a, "other-receipt", &p, &hub(), &target(), |_| panic!(
            "wrong receipt"
        )),
        Err(AdmitError::Stale)
    );
    let a = s.admit("receipt-a", &p).unwrap();
    assert!(
        s.patch(a, "receipt-a", &p, &hub(), &target(), |_| Err(
            PatchError::Invalid("executable")
        ))
        .is_err()
    );
    assert_eq!(s.authoritative(), &initial());
    assert_eq!(s.watermark(), 0);
}

#[test]
fn data_transition_invalidates_and_failed_probation_restores_g0() {
    let mut s = manager();
    let p = patch(&s);
    let a = s.admit("receipt-a", &p).unwrap();
    s.replace_data(initial().data).unwrap();
    assert_eq!(apply(&mut s, a, &p), Err(AdmitError::Consumed));
    let a = s.admit("receipt-a", &p).unwrap();
    apply(&mut s, a, &p).unwrap();
    s.authoritative_mut().data.clear();
    assert!(
        s.finish_unattended(true, &fixture(), |_| panic!("stale promotion"))
            .is_err()
    );
    let result = s
        .finish_unattended(false, &fixture(), |_| panic!("rollback judge"))
        .unwrap();
    assert!(matches!(result, Disposition::RolledBack(_)));
    assert_eq!(s.authoritative(), &initial());
    assert_eq!(s.watermark(), 1);
}
