use coglet_runtime::session_taint::{
    AuditEvent, AuditJournal, Call, InterceptError, Mode, Outcome, POLICY_KIND, Reason,
    SessionTaint, Sink,
};

#[derive(Default)]
struct Journal {
    events: Vec<AuditEvent>,
    fail: bool,
}

impl AuditJournal for Journal {
    type Error = &'static str;
    fn append(&mut self, event: &AuditEvent) -> Result<(), Self::Error> {
        if self.fail {
            return Err("journal unavailable");
        }
        self.events.push(event.clone());
        Ok(())
    }
}

fn gate(mode: Mode) -> SessionTaint {
    SessionTaint::new("session-a".into(), POLICY_KIND, mode).unwrap()
}

fn call() -> Call {
    Call {
        id: "call-1".into(),
        adapter: "http".into(),
        operation: "send".into(),
        sink: Sink::External,
        payload: b"private observation".to_vec(),
    }
}

// A minimal trusted dispatch boundary: a sink effect occurs only after the
// interceptor returned success. Payload and static grants are not rewritten.
fn dispatch(
    gate: &mut SessionTaint,
    call: &Call,
    granted: bool,
    journal: &mut Journal,
    effects: &mut Vec<Call>,
) -> Result<Outcome, InterceptError<&'static str>> {
    let outcome = gate.intercept(call, granted, journal)?;
    effects.push(call.clone());
    Ok(outcome)
}

#[test]
fn session_taint_blocks_exfiltration() {
    let mut gate = gate(Mode::Enforce);
    let mut journal = Journal::default();
    let mut effects = Vec::new();
    let call = call();
    gate.record_sensitive_read("mail".into());
    assert_eq!(
        dispatch(&mut gate, &call, true, &mut journal, &mut effects),
        Err(InterceptError::Rejected(Reason::TaintedExternalWrite))
    );
    assert!(effects.is_empty());
    assert_eq!(journal.events[0].outcome, Outcome::Rejected);
    assert_eq!(journal.events[0].taint_count, 1);

    gate.approve_out_of_band(&call);
    assert_eq!(
        dispatch(&mut gate, &call, true, &mut journal, &mut effects),
        Ok(Outcome::Allowed)
    );
    assert_eq!(journal.events[1].reason, Reason::OutOfBandApproval);
    assert_eq!(gate.taint_labels().len(), 1);
    assert!(gate.intercept(&call, true, &mut journal).is_err());
    assert!(gate.declassify("mail"));
    assert_eq!(
        dispatch(&mut gate, &call, true, &mut journal, &mut effects),
        Ok(Outcome::Allowed)
    );
    assert_eq!(effects, vec![call.clone(), call]);
}

#[test]
fn observe_vs_enforce_audit() {
    let mut gate = gate(Mode::Observe);
    let mut journal = Journal::default();
    let mut effects = Vec::new();
    let call = call();
    let original = call.clone();
    gate.record_sensitive_read("notes".into());
    assert_eq!(
        dispatch(&mut gate, &call, true, &mut journal, &mut effects),
        Ok(Outcome::WouldReject)
    );
    assert_eq!(effects, vec![original.clone()]);
    gate.set_mode(Mode::Enforce);
    assert_eq!(gate.mode(), Mode::Enforce);
    assert_eq!(
        dispatch(&mut gate, &call, true, &mut journal, &mut effects),
        Err(InterceptError::Rejected(Reason::TaintedExternalWrite))
    );
    assert_eq!(effects, vec![original.clone()]);
    assert_eq!(call, original);
    assert_eq!(journal.events.len(), 2);
    for event in &journal.events {
        assert_eq!(event.session, "session-a");
        assert_eq!(event.call_id, call.id);
        assert_eq!(event.reason, Reason::TaintedExternalWrite);
        assert_eq!(event.taint_count, 1);
    }
    assert_eq!(journal.events[0].mode, Mode::Observe);
    assert_eq!(journal.events[0].outcome, Outcome::WouldReject);
    assert_eq!(journal.events[1].mode, Mode::Enforce);
    assert_eq!(journal.events[1].outcome, Outcome::Rejected);
}

#[test]
fn unknown_policy_kind_fails_closed() {
    for mode in [Mode::Observe, Mode::Enforce] {
        for kind in ["", "Session-Taint", "session-taint-unknown"] {
            assert_eq!(
                SessionTaint::new("s".into(), kind, mode).unwrap_err().0,
                kind
            );
        }
    }
}

#[test]
fn approval_is_exact_one_shot_and_session_local() {
    let original = call();
    let mut variants = Vec::new();
    let mut changed = original.clone();
    changed.payload.push(0);
    variants.push(changed);
    let mut changed = original.clone();
    changed.adapter = "slack".into();
    variants.push(changed);
    let mut changed = original.clone();
    changed.operation = "post".into();
    variants.push(changed);
    let mut changed = original.clone();
    changed.id = "call-2".into();
    variants.push(changed);
    for changed in variants {
        let mut gate = gate(Mode::Enforce);
        let mut journal = Journal::default();
        gate.record_sensitive_read("mail".into());
        gate.approve_out_of_band(&original);
        assert_eq!(
            gate.intercept(&changed, true, &mut journal),
            Err(InterceptError::Rejected(Reason::TaintedExternalWrite))
        );
        if changed.id == original.id {
            assert!(gate.intercept(&original, true, &mut journal).is_err());
        }
    }
    let mut first = gate(Mode::Enforce);
    let mut second = SessionTaint::new("session-b".into(), POLICY_KIND, Mode::Enforce).unwrap();
    for gate in [&mut first, &mut second] {
        gate.record_sensitive_read("mail".into());
    }
    first.approve_out_of_band(&original);
    assert!(
        second
            .intercept(&original, true, &mut Journal::default())
            .is_err()
    );
}

#[test]
fn taint_is_sticky_across_reads_modes_and_partial_declassification() {
    let mut gate = gate(Mode::Enforce);
    let mut journal = Journal::default();
    let call = call();
    gate.record_sensitive_read("mail".into());
    gate.record_sensitive_read("notes".into());
    gate.approve_out_of_band(&call);
    gate.record_sensitive_read("notes".into());
    assert_eq!(gate.taint_labels().len(), 2);
    assert!(gate.intercept(&call, true, &mut journal).is_err());
    assert!(!gate.declassify("absent"));
    assert!(gate.declassify("mail"));
    assert!(gate.intercept(&call, true, &mut journal).is_err());
    gate.set_mode(Mode::Observe);
    gate.set_mode(Mode::Enforce);
    assert!(gate.intercept(&call, true, &mut journal).is_err());
    assert!(gate.declassify("notes"));
    assert_eq!(
        gate.intercept(&call, true, &mut journal),
        Ok(Outcome::Allowed)
    );
}

#[test]
fn static_grants_are_never_weakened_and_internal_sinks_are_allowed() {
    for mode in [Mode::Observe, Mode::Enforce] {
        let mut gate = gate(mode);
        let mut journal = Journal::default();
        let mut call = call();
        gate.record_sensitive_read("mail".into());
        gate.approve_out_of_band(&call);
        assert_eq!(
            gate.intercept(&call, false, &mut journal),
            Err(InterceptError::Rejected(Reason::StaticGrantDenied))
        );
        assert_eq!(journal.events[0].outcome, Outcome::Rejected);
        call.sink = Sink::Internal;
        assert_eq!(
            gate.intercept(&call, true, &mut journal),
            Ok(Outcome::Allowed)
        );
        assert_eq!(journal.events[1].reason, Reason::InternalSink);
    }
}

#[test]
fn journal_failure_prevents_effect_and_consumes_approval() {
    for mode in [Mode::Observe, Mode::Enforce] {
        let mut gate = gate(mode);
        let mut journal = Journal {
            fail: true,
            ..Journal::default()
        };
        let mut effects = Vec::new();
        let call = call();
        gate.record_sensitive_read("mail".into());
        gate.approve_out_of_band(&call);
        assert_eq!(
            dispatch(&mut gate, &call, true, &mut journal, &mut effects),
            Err(InterceptError::Journal("journal unavailable"))
        );
        assert!(effects.is_empty());
        assert!(journal.events.is_empty());
        gate.set_mode(Mode::Enforce);
        journal.fail = false;
        assert_eq!(
            gate.intercept(&call, true, &mut journal),
            Err(InterceptError::Rejected(Reason::TaintedExternalWrite))
        );
    }
}
