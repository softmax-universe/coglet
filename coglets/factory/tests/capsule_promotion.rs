//! Trace-to-capsule promotion (#649 criterion 3): compile -> unsigned statement -> signed
//! `manage.patch` -> fail-closed admission -> deterministic replay. Offline, no live world.
use coglet_factory::capability::SkillArgument as A;
use coglet_factory::capsule::*;
use coglet_factory_host::promotion::{Grant, Rejection, admit, capsule_path, stage};
use coglet_guest_rust::HostError;
use coglet_proto::manage_patch::{Patch, PatchError, code_tree_hash};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::collections::BTreeMap;

fn source() -> SourceSkill {
    SourceSkill {
        constants: map(vec![("store.fetch", map(vec![("bucket", t("tickets"))]))]),
    }
}
fn skill_digest() -> String {
    source().compute_digest().unwrap()
}
struct Archive {
    trace: Trace,
    source: SourceSkill,
}
impl Evidence for Archive {
    fn recorded_trace(&self, digest: &str) -> Result<Trace, HostError> {
        if digest != self.trace.digest {
            return Err(HostError::InvalidArgument);
        }
        Ok(self.trace.clone())
    }
    fn source_skill(&self, digest: &str) -> Result<SourceSkill, HostError> {
        if digest != self.source.compute_digest()? {
            return Err(HostError::InvalidArgument);
        }
        Ok(self.source.clone())
    }
}
fn compile_trace(trace: &Trace) -> Result<Capsule, HostError> {
    compile(
        &Archive {
            trace: trace.clone(),
            source: source(),
        },
        &trace.digest,
    )
}

fn t(s: &str) -> A {
    A::Text(s.into())
}
fn map<V>(items: Vec<(&str, V)>) -> BTreeMap<String, V> {
    items.into_iter().map(|(k, v)| (k.into(), v)).collect()
}
fn span(id: &str, action: &str, args: Vec<(&str, A)>, status: &str, out: Vec<(&str, A)>) -> Span {
    Span {
        id: id.into(),
        action: action.into(),
        instruction: None,
        args: map(args),
        outcome: Observed {
            status: status.into(),
            fields: map(out),
        },
    }
}
/// Three recorded actions plus one judgment step. The run fetched `ticket-77` for
/// `alice`; the fetch returned handle `h-9001`, later spans consume it.
fn trace() -> Trace {
    let mut judge = span(
        "summarize",
        "model.write",
        vec![("doc", t("h-9001"))],
        "succeeded",
        vec![("ok", A::Boolean(true))],
    );
    judge.instruction = Some("Summarize the document for the owner".into());
    Trace {
        skill_digest: skill_digest(),
        params: map(vec![("owner", t("alice")), ("ticket", t("ticket-77"))]),
        constants: vec![ConstantDecl {
            action: "store.fetch".into(),
            arg: "bucket".into(),
        }],
        spans: vec![
            span(
                "fetch",
                "store.fetch",
                vec![("bucket", t("tickets")), ("key", t("ticket-77"))],
                "succeeded",
                vec![("handle", t("h-9001"))],
            ),
            span(
                "label",
                "store.label",
                vec![("handle", t("h-9001")), ("who", t("alice"))],
                "succeeded",
                vec![("count", A::Integer(3))],
            ),
            judge,
        ],
        timeout_ticks: 50,
        digest: String::new(),
    }
    .seal()
    .unwrap()
}
fn capsule() -> Capsule {
    compile_trace(&trace()).unwrap()
}
fn params(owner: &str, ticket: &str) -> BTreeMap<String, A> {
    map(vec![("owner", t(owner)), ("ticket", t(ticket))])
}
fn outcome(step: &str, status: &str, out: Vec<(&str, A)>) -> Input {
    Input::Outcome {
        step: step.into(),
        observed: Observed {
            status: status.into(),
            fields: map(out),
        },
    }
}
fn warm_inputs() -> Vec<Input> {
    vec![
        outcome("fetch", "succeeded", vec![("handle", t("h-1234"))]),
        outcome("label", "succeeded", vec![("count", A::Integer(9))]),
        outcome("summarize", "succeeded", vec![("ok", A::Boolean(true))]),
    ]
}

fn live() -> BTreeMap<String, String> {
    BTreeMap::from([("bin/step.wasm".into(), "00".into())])
}
fn hub_key() -> SigningKey {
    SigningKey::from_bytes(&[2; 32])
}
fn hub() -> String {
    hex::encode(hub_key().verifying_key().as_bytes())
}
fn target() -> String {
    format!("coglet:{}", "11".repeat(32))
}
fn grant() -> Grant {
    Grant::new(["store.fetch", "store.label", "model.write"])
}
fn evidence() -> Archive {
    Archive {
        trace: trace(),
        source: source(),
    }
}
fn staged_value(generation: u64) -> serde_json::Value {
    let s = stage(&evidence(), &trace().digest, &grant(), &live(), generation).unwrap();
    serde_json::to_value(s).unwrap()
}
fn sign_with(mut value: serde_json::Value, key: &SigningKey) -> Patch {
    value["signature"] = json!("00".repeat(64));
    let unsigned = Patch::from_value(value.clone()).unwrap();
    let sig = key.sign(&unsigned.preimage(&hub(), &target()).unwrap());
    value["signature"] = json!(hex::encode(sig.to_bytes()));
    Patch::from_value(value).unwrap()
}
fn signed(value: serde_json::Value) -> Patch {
    sign_with(value, &hub_key())
}
fn admit_ok(p: &Patch) -> Result<coglet_factory_host::promotion::Promoted, Rejection> {
    admit(p, &hub(), &target(), &live(), 0, &grant())
}

#[test]
fn promotion_accepts_signed_parameterized_in_grant_capsule() {
    let c = capsule();
    let value = staged_value(1);
    assert_eq!(value["files"].as_array().unwrap().len(), 1);
    assert_eq!(value["files"][0]["path"], capsule_path(&c));
    assert!(capsule_path(&c).starts_with("skills/capsule-"));
    let promoted = admit_ok(&signed(value)).unwrap();
    assert_eq!(promoted.capsule, c);
    assert_eq!(promoted.candidate.generation(), 1);
    assert!(promoted.candidate.files().contains_key(&capsule_path(&c)));
    assert!(promoted.candidate.files().contains_key("bin/step.wasm"));
    // Unrelated live files are preserved.
    assert_eq!(promoted.candidate.files()["bin/step.wasm"], "00");
    let mut with = live();
    with.insert(capsule_path(&c), hex::encode(c.to_json().unwrap()));
    assert_eq!(
        promoted.candidate.revision(),
        code_tree_hash(&with).unwrap()
    );
}

#[test]
fn unsigned_zero_wrong_key_and_tampered_signatures_reject() {
    let value = staged_value(1);
    let mut zero = value.clone();
    zero["signature"] = json!("00".repeat(64));
    assert_eq!(
        admit_ok(&Patch::from_value(zero).unwrap()).unwrap_err(),
        Rejection::Signature
    );
    let wrong = sign_with(value.clone(), &SigningKey::from_bytes(&[3; 32]));
    assert_eq!(admit_ok(&wrong).unwrap_err(), Rejection::Signature);
    // Signature over one capsule does not cover a different generation.
    let mut tampered = signed(value).value().clone();
    tampered["generation"] = json!(2);
    assert_eq!(
        admit_ok(&Patch::from_value(tampered).unwrap()).unwrap_err(),
        Rejection::Signature
    );
    // An unsigned statement cannot even be turned into a Patch without a signature field.
    assert!(Patch::from_value(staged_value(1)).is_err());
}

#[test]
fn unparameterized_traces_and_capsules_reject() {
    // Hardcoded literal (no slot/output/declared constant) refuses at compile time.
    let mut hard = trace();
    hard.spans[0].args.insert("key".into(), t("ticket-LITERAL"));
    let hard = hard.seal().unwrap();
    let e = Archive {
        trace: hard.clone(),
        source: source(),
    };
    assert_eq!(
        stage(&e, &hard.digest, &grant(), &live(), 1).unwrap_err(),
        Rejection::Compile
    );
    // A validly digested capsule whose steps bind no slot is not parameterized.
    let mut c = capsule();
    c.slots.clear();
    for s in &mut c.steps {
        s.args.clear();
    }
    c.digest = c.compute_digest().unwrap();
    let mut value = staged_value(1);
    value["files"][0]["bytes"] = json!(hex::encode(c.to_json().unwrap()));
    value["files"][0]["path"] = json!(capsule_path(&c));
    let mut with = live();
    with.insert(capsule_path(&c), hex::encode(c.to_json().unwrap()));
    value["revision"] = json!(code_tree_hash(&with).unwrap());
    // Capsule::validate requires at least one slot, so this is refused as malformed.
    assert_eq!(admit_ok(&signed(value)).unwrap_err(), Rejection::Shape);
    // Slot declared but never bound: forged-but-digested capsule is Unparameterized.
    let mut c = capsule();
    for s in &mut c.steps {
        s.args.retain(|_, b| !matches!(b, Binding::Slot(_)));
    }
    c.digest = c.compute_digest().unwrap();
    let mut value = staged_value(1);
    let mut with = live();
    with.insert(capsule_path(&c), hex::encode(c.to_json().unwrap()));
    value["files"][0] =
        json!({"path": capsule_path(&c), "bytes": hex::encode(c.to_json().unwrap())});
    value["revision"] = json!(code_tree_hash(&with).unwrap());
    assert_eq!(
        admit_ok(&signed(value)).unwrap_err(),
        Rejection::Unparameterized
    );
}

#[test]
fn out_of_grant_capsules_reject_at_stage_and_admit() {
    let narrow = Grant::new(["store.fetch", "store.label"]); // lacks model.write
    assert_eq!(
        stage(&evidence(), &trace().digest, &narrow, &live(), 1).unwrap_err(),
        Rejection::OutOfGrant
    );
    // A statement staged under a wider grant is still refused by the narrower receiver.
    let p = signed(staged_value(1));
    assert_eq!(
        admit(&p, &hub(), &target(), &live(), 0, &narrow).unwrap_err(),
        Rejection::OutOfGrant
    );
}

#[test]
fn malformed_shape_stale_base_and_replayed_generation_reject() {
    let value = staged_value(1);
    // Wrong path for the capsule digest.
    let mut bad = value.clone();
    bad["files"][0]["path"] = json!("skills/capsule-other/capsule.json");
    assert_eq!(admit_ok(&signed(bad)).unwrap_err(), Rejection::Shape);
    // Extra file alongside the capsule.
    let mut extra = value.clone();
    extra["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path": "zz.txt", "bytes": "00"}));
    assert_eq!(admit_ok(&signed(extra)).unwrap_err(), Rejection::Shape);
    // Non-capsule bytes.
    let mut junk = value.clone();
    junk["files"][0]["bytes"] = json!(hex::encode(b"{}"));
    assert_eq!(admit_ok(&signed(junk)).unwrap_err(), Rejection::Shape);
    // Stale base / generation at or below the watermark.
    let p = signed(value);
    let mut moved = live();
    moved.insert("data.txt".into(), "01".into());
    assert_eq!(
        admit(&p, &hub(), &target(), &moved, 0, &grant()).unwrap_err(),
        Rejection::Patch(PatchError::Conflict("stale_base"))
    );
    assert_eq!(
        admit(&p, &hub(), &target(), &live(), 1, &grant()).unwrap_err(),
        Rejection::Patch(PatchError::Conflict("generation"))
    );
    assert!(stage(&evidence(), &trace().digest, &grant(), &live(), 0).is_err());
}

#[test]
fn promoted_capsule_replays_to_the_same_state_hash_with_only_the_judgment_step_residual() {
    let direct = replay(
        &capsule(),
        params("bob", "ticket-5"),
        10,
        &warm_inputs()[..2],
    )
    .unwrap();
    let promoted = admit_ok(&signed(staged_value(1))).unwrap();
    // Round-trip through the delivered bytes, as the receiver would load /code/skills.
    let delivered = String::from_utf8(
        hex::decode(&promoted.candidate.files()[&capsule_path(&promoted.capsule)]).unwrap(),
    )
    .unwrap();
    let loaded = Capsule::from_json(&delivered).unwrap();
    assert_eq!(loaded, capsule());
    let a = replay(&loaded, params("bob", "ticket-5"), 10, &warm_inputs()[..2]).unwrap();
    let b = replay(&loaded, params("bob", "ticket-5"), 10, &warm_inputs()[..2]).unwrap();
    assert_eq!(a.state_digest, b.state_digest);
    assert_eq!(a.state_digest, direct.state_digest);
    assert_eq!(a.requests, direct.requests);
    // Only the explicit judgment step is residual; deterministic spans issue no model request.
    assert_eq!(a.residual_requests, 1);
    assert_eq!(a.residual_requests, direct.residual_requests);
    // Different parameters take the same path to a different state.
    let other = replay(
        &loaded,
        params("carol", "ticket-6"),
        10,
        &warm_inputs()[..2],
    )
    .unwrap();
    assert_ne!(other.state_digest, a.state_digest);
}
