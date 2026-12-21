//! Drives `Capsule::trial` through a recording host boundary (shaped like the
//! guest `Host` trait: one `call(operation, bytes)` plus `write_file`). The trial
//! itself is pure data; this test plays the embedding runtime that turns each
//! committed `TrialCall` into a host effect, and proves what the host observes:
//! zero model calls on the warm path, byte-identical replay, and on any tripped
//! guard exactly one handoff, no further capsule calls, no `/data` write, and
//! nothing outside the capsule's declared operations. No new dependency.
use coglet_surface_rust::skill_capsule::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Emit,
    Llm,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Seen {
    Call(Operation, String),
    Write(String),
}
#[derive(Default)]
struct RecordingHost {
    seen: Vec<Seen>,
}
impl RecordingHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        self.seen
            .push(Seen::Call(op, String::from_utf8(bytes.to_vec()).unwrap()));
        0
    }
    fn write_file(&mut self, path: &str, _bytes: &[u8]) {
        self.seen.push(Seen::Write(path.into()));
    }
    fn llm_calls(&self) -> usize {
        self.seen
            .iter()
            .filter(|s| matches!(s, Seen::Call(Operation::Llm, _)))
            .count()
    }
    fn data_writes(&self) -> usize {
        self.seen
            .iter()
            .filter(|s| matches!(s, Seen::Write(p) if p.starts_with("/data")))
            .count()
    }
}

fn int(n: i64) -> Value {
    Value::Integer(n)
}
fn f(k: &str, v: Value) -> Fields {
    vec![(k.into(), v)]
}
fn show(v: &Value) -> String {
    match v {
        Value::Text(s) => format!("t{}:{s}", s.len()),
        Value::Integer(n) => format!("i{n}"),
        Value::Boolean(b) => format!("b{b}"),
    }
}
fn canon(fields: &Fields) -> String {
    let mut rows: Vec<_> = fields
        .iter()
        .map(|(k, v)| format!("{k}={}", show(v)))
        .collect();
    rows.sort();
    rows.join(";")
}
/// Deterministic 64-bit FNV-1a over canonical output text (no hash dependency).
fn digest(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn fixture() -> (Trace, Vec<Step>, Vec<RecordedOutcome>) {
    let trace = Trace {
        id: "archive-1".into(),
        source_skill: "skill-delivery".into(),
        parameters: f("destination", Value::Text("Paris".into())),
        calls: vec![
            ArchivedCall {
                id: "lookup".into(),
                operation: "route.lookup".into(),
                authorized: true,
                succeeded: true,
                arguments: f("city", Value::Text("Paris".into())),
                outputs: f("route", int(7)),
            },
            ArchivedCall {
                id: "describe".into(),
                operation: "route.describe".into(),
                authorized: true,
                succeeded: true,
                arguments: f("route", int(7)),
                outputs: f("ready", Value::Boolean(true)),
            },
            ArchivedCall {
                id: "book".into(),
                operation: "route.book".into(),
                authorized: true,
                succeeded: true,
                arguments: f("route", int(7)),
                outputs: f("ticket", int(99)),
            },
        ],
    };
    let out = |call: &str, field: &str| Binding::Output {
        call: call.into(),
        field: field.into(),
    };
    let step = |call: &str, op: &str, arg: &str, b: Binding, gf: &str, gv: Value| Step {
        call: call.into(),
        operation: op.into(),
        arguments: vec![(arg.into(), b)],
        guards: vec![Guard {
            field: gf.into(),
            equals: gv,
        }],
        instruction: None,
    };
    let steps = vec![
        step(
            "lookup",
            "route.lookup",
            "city",
            Binding::Parameter("destination".into()),
            "route",
            int(7),
        ),
        step(
            "describe",
            "route.describe",
            "route",
            out("lookup", "route"),
            "ready",
            Value::Boolean(true),
        ),
        step(
            "book",
            "route.book",
            "route",
            out("lookup", "route"),
            "ticket",
            int(99),
        ),
    ];
    let outcomes = trace
        .calls
        .iter()
        .map(|c| RecordedOutcome {
            call: c.id.clone(),
            operation: c.operation.clone(),
            succeeded: c.succeeded,
            outputs: c.outputs.clone(),
        })
        .collect();
    (trace, steps, outcomes)
}

/// Embedding-runtime stand-in. Every committed call becomes one `Emit`; any
/// non-`Completed` stop becomes exactly one `Llm` handoff and ends the run.
/// `/data` is written only once, after a `Completed` stop. Returns the trial.
fn drive(
    capsule: &Capsule,
    declared: &BTreeSet<String>,
    params: &Fields,
    outcomes: &[RecordedOutcome],
    host: &mut RecordingHost,
) -> Trial {
    let trial = capsule.trial(params, outcomes).unwrap();
    for c in &trial.calls {
        assert!(
            declared.contains(&c.operation),
            "out-of-grant {}",
            c.operation
        );
        let line = format!(
            "{}|{}|{}",
            c.operation,
            canon(&c.arguments),
            canon(&c.outputs)
        );
        assert_eq!(host.call(Operation::Emit, line.as_bytes()), 0);
    }
    match &trial.stop {
        Stop::Completed => host.write_file("/data/state.json", b"{}"),
        stop => {
            let line = format!("{}|{stop:?}", trial.source_skill);
            assert_eq!(host.call(Operation::Llm, line.as_bytes()), 0);
        }
    }
    trial
}

fn declared(steps: &[Step]) -> BTreeSet<String> {
    steps.iter().map(|s| s.operation.clone()).collect()
}
fn emits(host: &RecordingHost) -> usize {
    host.seen
        .iter()
        .filter(|s| matches!(s, Seen::Call(Operation::Emit, _)))
        .count()
}

#[test]
fn warm_path_makes_zero_model_calls_and_replays_identically() {
    let (t, s, o) = fixture();
    let c = Capsule::compile(&t, &s).unwrap();
    let ops = declared(&s);
    let params = f("destination", Value::Text("Tokyo".into()));
    let mut runs = Vec::new();
    for _ in 0..2 {
        let mut host = RecordingHost::default();
        let trial = drive(&c, &ops, &params, &o, &mut host);
        assert_eq!(trial.stop, Stop::Completed);
        assert_eq!(host.llm_calls(), 0, "warm path must not call the model");
        assert_eq!(emits(&host), 3);
        assert_eq!(host.data_writes(), 1);
        let text: String = host
            .seen
            .iter()
            .map(|s| format!("{s:?}\n"))
            .collect::<String>();
        runs.push((host.seen.clone(), digest(&text)));
    }
    assert_eq!(
        runs[0], runs[1],
        "recorded call sequence + digest replay-equal"
    );
    // Parameterized: a different destination changes the sequence, same shape.
    let mut other = RecordingHost::default();
    drive(
        &c,
        &ops,
        &f("destination", Value::Text("Oslo".into())),
        &o,
        &mut other,
    );
    assert_ne!(other.seen, runs[0].0);
    assert_eq!(other.llm_calls(), 0);
}

fn assert_single_handoff(host: &RecordingHost, trial: &Trial, committed: usize) {
    assert_eq!(host.llm_calls(), 1, "exactly one residual/source handoff");
    assert_eq!(emits(host), committed);
    assert_eq!(trial.calls.len(), committed);
    assert_eq!(
        host.data_writes(),
        0,
        "no /data write before/at the handoff"
    );
    // The handoff is the final host observation: nothing runs after the trip.
    assert!(matches!(
        host.seen.last(),
        Some(Seen::Call(Operation::Llm, _))
    ));
}

#[test]
fn every_fallback_reason_hands_off_once_without_data_writes_or_further_calls() {
    let (t, s, o) = fixture();
    let c = Capsule::compile(&t, &s).unwrap();
    let ops = declared(&s);
    let p = &t.parameters;

    // MissingOutcome: recording prefix ends after the first call.
    let mut host = RecordingHost::default();
    let trial = drive(&c, &ops, p, &o[..1], &mut host);
    assert_eq!(
        trial.stop,
        Stop::Fallback {
            call: "describe".into(),
            reason: FallbackReason::MissingOutcome
        }
    );
    assert_single_handoff(&host, &trial, 1);

    // Unsuccessful: the second observed call failed; the third must not run.
    let mut bad = o.clone();
    bad[1].succeeded = false;
    let mut host = RecordingHost::default();
    let trial = drive(&c, &ops, p, &bad, &mut host);
    assert_eq!(
        trial.stop,
        Stop::Fallback {
            call: "describe".into(),
            reason: FallbackReason::Unsuccessful
        }
    );
    assert_single_handoff(&host, &trial, 1);

    // Guard: the first observation violates its precondition-style guard.
    let mut bad = o.clone();
    bad[0].outputs = f("route", int(8));
    let mut host = RecordingHost::default();
    let trial = drive(&c, &ops, p, &bad, &mut host);
    assert_eq!(
        trial.stop,
        Stop::Fallback {
            call: "lookup".into(),
            reason: FallbackReason::Guard
        }
    );
    assert_single_handoff(&host, &trial, 0);

    // Guard on the last step: earlier calls commit, the tripped one does not.
    let mut bad = o.clone();
    bad[2].outputs = f("ticket", int(100));
    let mut host = RecordingHost::default();
    let trial = drive(&c, &ops, p, &bad, &mut host);
    assert_eq!(
        trial.stop,
        Stop::Fallback {
            call: "book".into(),
            reason: FallbackReason::Guard
        }
    );
    assert_single_handoff(&host, &trial, 2);
}

#[test]
fn residual_instruction_hands_off_once_and_runs_nothing_after() {
    let (t, mut s, o) = fixture();
    s[1].instruction = Some("Choose a route explanation for the traveler".into());
    let c = Capsule::compile(&t, &s).unwrap();
    let ops = declared(&s);
    let mut host = RecordingHost::default();
    let trial = drive(&c, &ops, &t.parameters, &o, &mut host);
    assert!(matches!(&trial.stop, Stop::Residual { call, .. } if call == "describe"));
    assert_single_handoff(&host, &trial, 1);
    // The source skill is named in the handoff so a pinned fallback is possible.
    assert!(matches!(
        host.seen.last(),
        Some(Seen::Call(Operation::Llm, line)) if line.starts_with("skill-delivery|")
    ));
}

#[test]
fn only_declared_operations_are_ever_emitted() {
    let (t, s, o) = fixture();
    let c = Capsule::compile(&t, &s).unwrap();
    let ops = declared(&s);
    assert_eq!(ops.len(), 3);
    // Outcome recordings for an operation outside the plan are refused as
    // evidence errors before any host effect can occur.
    let mut rogue = o.clone();
    rogue[1].operation = "fs.delete".into();
    assert_eq!(c.trial(&t.parameters, &rogue), Err(Error::Evidence));
    let mut host = RecordingHost::default();
    let trial = drive(&c, &ops, &t.parameters, &o, &mut host);
    for c in &trial.calls {
        assert!(ops.contains(&c.operation));
    }
    assert!(host.seen.iter().all(|s| match s {
        Seen::Call(Operation::Emit, line) => ops.iter().any(|o| line.starts_with(o.as_str())),
        _ => true,
    }));
}
