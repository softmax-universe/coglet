//! Trace-to-capsule compiler and pure executor (#649), through the public library and
//! its trusted-local evidence boundary. No model, shell, database or live world.
use coglet_factory::capability::SkillArgument as A;
use coglet_factory::capsule::*;
use coglet_guest_rust::HostError;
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

#[test]
fn compiles_recorded_multistep_trace_into_parameterized_capsule() {
    let c = capsule();
    assert_eq!(c.skill_digest, skill_digest());
    assert_eq!(c.trace_digest, trace().digest);
    assert_eq!(
        c.slots,
        map(vec![("owner", Kind::Text), ("ticket", Kind::Text)])
    );
    assert_eq!(c.steps[0].args["key"], Binding::Slot("ticket".into()));
    assert_eq!(c.steps[0].args["bucket"], Binding::Const(t("tickets")));
    assert_eq!(
        c.steps[1].args["handle"],
        Binding::Output {
            step: "fetch".into(),
            field: "handle".into()
        }
    );
    assert_eq!(c.steps[1].args["who"], Binding::Slot("owner".into()));
    // No recorded literal survives outside declared constants.
    let text = c.to_json().unwrap();
    assert!(!text.contains("alice") && !text.contains("ticket-77") && !text.contains("h-9001"));
    assert_eq!(Capsule::from_json(&text).unwrap(), c);
    assert_eq!(compile_trace(&trace()).unwrap().digest, c.digest);
}

#[test]
fn warm_path_runs_new_parameters_with_zero_model_requests() {
    let c = capsule();
    let run = replay(&c, params("bob", "ticket-5"), 10, &warm_inputs()[..2]).unwrap();
    assert_eq!(
        run.requests[0],
        Request::Action {
            step: "fetch".into(),
            action: "store.fetch".into(),
            args: map(vec![("bucket", t("tickets")), ("key", t("ticket-5"))]),
        }
    );
    // The recorded handle is replaced by the new run's observed output and slot values.
    assert_eq!(
        run.requests[1],
        Request::Action {
            step: "label".into(),
            action: "store.label".into(),
            args: map(vec![("handle", t("h-1234")), ("who", t("bob"))]),
        }
    );
    assert!(matches!(run.requests[2], Request::Residual { .. }));
    // Only the explicit judgment step is residual; deterministic spans need no model.
    assert_eq!(run.residual_requests, 1);
    // A completely deterministic capsule reaches Done with zero residual/model requests.
    let mut deterministic = trace();
    deterministic.spans.pop();
    let deterministic = compile_trace(&deterministic.seal().unwrap()).unwrap();
    let warm = replay(
        &deterministic,
        params("bob", "ticket-5"),
        10,
        &warm_inputs()[..2],
    )
    .unwrap();
    assert_eq!(warm.state.phase(), Phase::Done);
    assert_eq!(warm.residual_requests, 0);
    let full = replay(&c, params("bob", "ticket-5"), 10, &warm_inputs()).unwrap();
    assert_eq!(full.requests.last(), Some(&Request::Done));
    assert_eq!(full.state.phase(), Phase::Done);
    assert_eq!(full.residual_requests, 1);
}

#[test]
fn deterministic_serialized_replay_and_state_digest() {
    let c = capsule();
    let log = serde_json::to_string(&warm_inputs()).unwrap();
    let inputs: Vec<Input> = serde_json::from_str(&log).unwrap();
    let a = replay(&c, params("bob", "ticket-5"), 10, &inputs).unwrap();
    let b = replay(
        &Capsule::from_json(&c.to_json().unwrap()).unwrap(),
        params("bob", "ticket-5"),
        10,
        &inputs,
    )
    .unwrap();
    assert_eq!(a, b);
    assert_eq!(a.state_digest, b.state_digest);
    // State survives serialization byte-for-byte and continues identically.
    let (mid, _) = {
        let (s0, _) = start(&c, params("bob", "ticket-5"), 10).unwrap();
        step(&c, &s0, &inputs[0]).unwrap()
    };
    let saved = serde_json::to_string(&mid).unwrap();
    let restored = State::restore(&c, params("bob", "ticket-5"), 10, &inputs[..1], &saved).unwrap();
    assert_eq!(
        restored.state_digest().unwrap(),
        mid.state_digest().unwrap()
    );
    assert_eq!(
        step(&c, &restored, &inputs[1]).unwrap(),
        step(&c, &mid, &inputs[1]).unwrap()
    );
    // Different parameters yield a different identity.
    let other = replay(&c, params("carol", "ticket-5"), 10, &inputs).unwrap();
    assert_ne!(other.state_digest, a.state_digest);
}

#[test]
fn guard_trip_hands_to_fallback_without_corrupting_state() {
    let c = capsule();
    let (s0, _) = start(&c, params("bob", "ticket-5"), 10).unwrap();
    let (s1, _) = step(&c, &s0, &warm_inputs()[0]).unwrap();
    let before = s1.state_digest().unwrap();
    for bad_input in [
        outcome("label", "failed", vec![]),
        outcome("label", "succeeded", vec![("count", t("three"))]),
        outcome(
            "label",
            "succeeded",
            vec![("count", A::Integer(1)), ("extra", A::Integer(1))],
        ),
        Input::Tick { at: 10 + 51 },
    ] {
        let (tripped, request) = step(&c, &s1, &bad_input).unwrap();
        assert!(
            matches!(&request, Request::Fallback { skill_digest: pinned, .. } if *pinned == skill_digest())
        );
        assert_eq!(tripped.phase(), Phase::Tripped);
        // Progress and recorded outputs are exactly the last good state's.
        assert_eq!(
            (tripped.next(), &tripped.outputs()),
            (s1.next(), &s1.outputs())
        );
        assert_eq!(
            s1.state_digest().unwrap(),
            before,
            "input state is never mutated"
        );
        // A tripped run accepts nothing further: no silent resume.
        assert!(step(&c, &tripped, &warm_inputs()[1]).is_err());
    }
    // An in-budget tick only waits.
    assert_eq!(
        step(&c, &s1, &Input::Tick { at: 60 }).unwrap().1,
        Request::Wait
    );
}

#[test]
fn invalid_ids_args_and_size_refuse_atomically() {
    let c = capsule();
    let (s0, _) = start(&c, params("bob", "ticket-5"), 10).unwrap();
    let before = s0.state_digest().unwrap();
    // Wrong step id, stale tick, oversized text, malformed status: error, no new state.
    assert!(
        step(
            &c,
            &s0,
            &outcome("label", "succeeded", vec![("count", A::Integer(1))])
        )
        .is_err()
    );
    assert!(step(&c, &s0, &outcome("nope", "succeeded", vec![])).is_err());
    assert!(step(&c, &s0, &Input::Tick { at: 9 }).is_err());
    assert!(step(&c, &s0, &outcome("fetch", "Bad Status", vec![])).is_err());
    assert_eq!(
        step(
            &c,
            &s0,
            &outcome(
                "fetch",
                "succeeded",
                vec![("handle", A::Text("x".repeat(MAX_TEXT + 1)))]
            )
        )
        .unwrap_err(),
        HostError::ResourceExhausted
    );
    assert_eq!(s0.state_digest().unwrap(), before);
    // Bad parameters never start a run.
    assert!(start(&c, map(vec![("owner", t("bob"))]), 10).is_err());
    assert!(
        start(
            &c,
            map(vec![("owner", A::Integer(1)), ("ticket", t("x"))]),
            10
        )
        .is_err()
    );
    assert!(start(&c, params("bob\n", "x"), 10).is_err());
    // A replay with one bad input in the middle yields nothing at all.
    let mut inputs = warm_inputs();
    inputs[1] = outcome("summarize", "succeeded", vec![]);
    assert!(replay(&c, params("bob", "ticket-5"), 10, &inputs).is_err());
    assert!(
        replay(
            &c,
            params("bob", "ticket-5"),
            10,
            &vec![Input::Tick { at: 11 }; 65]
        )
        .is_err()
    );
    // Serialized progress cannot skip actions: restore replays the supplied records.
    let saved = serde_json::to_string(&s0).unwrap();
    let forged = saved.replace("\"next\":0", "\"next\":2");
    assert!(State::restore(&c, params("bob", "ticket-5"), 10, &[], &forged).is_err());
    assert!(
        State::restore(
            &c,
            params("bob", "ticket-5"),
            10,
            &warm_inputs()[..1],
            &saved
        )
        .is_err()
    );
    // Tampered/oversized capsules fail validation.
    let mut tampered = c.clone();
    tampered.steps[0].action = "store.delete".into();
    assert!(tampered.validate().is_err());
    assert_eq!(
        Capsule::from_json(&" ".repeat(MAX_CAPSULE_BYTES + 1)).unwrap_err(),
        HostError::ResourceExhausted
    );
    assert!(
        Capsule::from_json(
            &c.to_json()
                .unwrap()
                .replace("\"version\":\"capsule.v1\"", "\"version\":\"capsule.v2\"")
        )
        .is_err()
    );
    assert!(
        Capsule::from_json(
            &c.to_json()
                .unwrap()
                .replace("}", ",\"shell\":\"rm -rf /\"}")
        )
        .is_err()
    );
}

#[test]
fn compiler_rejects_guessed_hardcoded_unverified_or_incomplete_evidence() {
    let reseal = |f: &dyn Fn(&mut Trace)| {
        let mut tr = trace();
        f(&mut tr);
        tr.seal().unwrap()
    };
    // Literal with no slot, prior output or declared constant: hardcoded binding.
    assert!(compile_trace(&reseal(&|tr| tr.constants.clear())).is_err());
    assert!(
        compile_trace(&reseal(&|tr| {
            tr.spans[1].args.insert("note".into(), t("literal"));
        }))
        .is_err()
    );
    // Same literal could belong to two slots: guessed binding.
    assert!(
        compile_trace(&reseal(&|tr| {
            tr.params.insert("alias".into(), t("alice"));
        }))
        .is_err()
    );
    // Forward references are not bindings.
    assert!(compile_trace(&reseal(&|tr| tr.spans.swap(0, 1))).is_err());
    // Unverified: digest not matching content, or non-hex digests.
    let mut bad = trace();
    bad.spans[0].args.insert("key".into(), t("ticket-78"));
    assert!(compile_trace(&bad).is_err());
    assert!(compile_trace(&reseal(&|tr| tr.skill_digest = "abc".into())).is_err());
    // Failed spans are not verified evidence; incomplete and oversized traces refuse.
    assert!(compile_trace(&reseal(&|tr| tr.spans[1].outcome.status = "failed".into())).is_err());
    assert!(compile_trace(&reseal(&|tr| tr.spans.truncate(1))).is_err());
    assert!(compile_trace(&reseal(&|tr| tr.timeout_ticks = 0)).is_err());
    assert!(compile_trace(&reseal(&|tr| tr.spans[2].id = "fetch".into())).is_err());
    assert!(compile_trace(&reseal(&|tr| tr.spans[0].id = "Bad Id".into())).is_err());
    assert!(
        compile_trace(&reseal(&|tr| {
            for i in 0..=MAX_STEPS {
                let mut s = tr.spans[0].clone();
                s.id = format!("s{i}");
                tr.spans.push(s);
            }
        }))
        .is_err()
    );
    assert!(
        compile_trace(&reseal(&|tr| {
            tr.params
                .insert("big".into(), A::Text("x".repeat(MAX_TEXT + 1)));
        }))
        .is_err()
    );
}

#[test]
fn library_boundary_resolves_only_retained_evidence_without_world_effects() {
    let archive = Archive {
        trace: trace(),
        source: source(),
    };
    let c = compile(&archive, &archive.trace.digest).unwrap();
    assert_eq!(c, capsule());
    let mut invented = trace();
    invented.spans[0].args.insert("key".into(), t("other"));
    invented = invented.seal().unwrap();
    assert!(compile(&archive, &invented.digest).is_err());
    // A declaration cannot turn an invocation parameter into a source constant.
    invented.constants.push(ConstantDecl {
        action: "store.fetch".into(),
        arg: "key".into(),
    });
    assert!(compile_trace(&invented.seal().unwrap()).is_err());
    let wrong_source = Archive {
        trace: trace(),
        source: SourceSkill {
            constants: BTreeMap::new(),
        },
    };
    assert!(compile(&wrong_source, &wrong_source.trace.digest).is_err());
    // The entire usable boundary needs only borrowed archive data, not a Host,
    // model, shell, file handle, database, patcher or live adapter.
    let run = replay(&c, params("bob", "ticket-5"), 10, &warm_inputs()).unwrap();
    assert_eq!(run.state.phase(), Phase::Done);
}
