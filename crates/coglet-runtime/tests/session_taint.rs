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

// Below: the same policy through the runtime's own adapter dispatch path.
mod runtime {
    use super::*;
    use coglet_runtime::{
        RuntimeService, SessionTaintPolicy, SurfaceBinding, SurfaceSession,
        TrustedExtensionCatalog, cbor, digest,
    };
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};

    const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const RAW: &[u8] = include_bytes!("../examples/trusted-extension-catalog.json");

    /// Signals that an append is in progress, then waits for its release.
    type Hold = (mpsc::Sender<()>, mpsc::Receiver<()>);

    #[derive(Clone, Default)]
    struct Shared {
        events: Arc<Mutex<Vec<AuditEvent>>>,
        fail: Arc<AtomicBool>,
        hold: Arc<Mutex<Option<Hold>>>,
    }
    impl AuditJournal for Shared {
        type Error = String;
        fn append(&mut self, event: &AuditEvent) -> Result<(), String> {
            if let Some((entered, release)) = self.hold.lock().unwrap().take() {
                entered.send(()).unwrap();
                // A dropped sender also releases, so a failed test cannot hang.
                let _ = release.recv();
            }
            if self.fail.load(Ordering::SeqCst) {
                return Err("journal unavailable".into());
            }
            self.events.lock().unwrap().push(event.clone());
            Ok(())
        }
    }

    fn id(n: usize) -> String {
        n.to_string().repeat(32)
    }

    struct Fixture {
        service: Arc<Mutex<RuntimeService>>,
        session: SurfaceSession,
        journal: Shared,
        now: u64,
        dir: tempfile::TempDir,
    }

    impl Fixture {
        /// A coglet granted `game.state` (read) and the listed actions, with
        /// one pending call of each action in order.
        fn new(actions: &[&str], mode: Option<Mode>) -> Self {
            let cases: Value =
                serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
            let mut setup = cases
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == "no-effects")
                .unwrap()["steps"][0]["send"]
                .clone();
            setup["manifest"]["id"] = json!(C);
            setup["manifest"]["subscriptions"] = json!(["game.observation"]);
            setup["initial_actions"] = actions
                .iter()
                .enumerate()
                .map(|(n, op)| {
                    let args = if *op == "game.helper_spawn" {
                        json!({})
                    } else {
                        json!({"tile":7})
                    };
                    json!({"coglet":C,"id":id(n),"capability":op,"args":args,
                        "deadline":50_000_000,"correlation_id":id(5)})
                })
                .collect();
            setup["initial_effect_ids"]["actions"] =
                (0..actions.len()).map(id).collect::<Vec<_>>().into();
            let dir = tempfile::tempdir().unwrap();
            let mut service = RuntimeService::open_with_catalog(
                &dir.path().join("state.wal"),
                &setup,
                128,
                TrustedExtensionCatalog::from_pinned_bytes(RAW, &digest(RAW)).unwrap(),
            )
            .unwrap();
            let journal = Shared::default();
            if let Some(mode) = mode {
                let policy = SessionTaintPolicy {
                    sensitive: [
                        ("game.state".into(), "state".into()),
                        ("game.helper_spawn".into(), "helper".into()),
                    ]
                    .into(),
                    external_sinks: ["game.move".into()].into(),
                };
                service
                    .enable_session_taint(gate(mode), policy.clone(), Box::new(journal.clone()))
                    .unwrap();
                assert!(
                    service
                        .enable_session_taint(gate(mode), policy, Box::new(journal.clone()))
                        .is_err()
                );
            }
            let service = Arc::new(Mutex::new(service));
            let session = SurfaceSession::with_service(
                SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
                service.clone(),
            )
            .unwrap();
            let mut fixture = Self {
                service,
                session,
                journal,
                now: 100,
                dir,
            };
            fixture.send(
                "hello",
                json!({"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":id(1)}),
            );
            fixture.send("capabilities", capabilities());
            fixture.send(
                "grants",
                json!({"epoch":1,"entries":[{"coglet":C,
                    "operations":["game.state","game.observation","game.move","game.helper_spawn"],
                    "resources":["game.control","game.helper","game.overlay"],
                    "expires":100_000_000}],"correlation_id":id(3)}),
            );
            while fixture.session.pop().is_some() {}
            fixture
        }

        fn send(&mut self, kind: &str, body: Value) {
            self.now += 1;
            let raw = cbor(&json!({"type":kind,"body":body})).unwrap();
            assert_eq!(self.session.send(&raw, self.now), 0, "{kind}");
        }

        fn read_state(&mut self) {
            self.now += 1;
            self.session
                .request_read(C, "game.state", json!({}), &id(8), 1_000_000, self.now)
                .unwrap();
            while self.session.pop().is_some() {}
            self.send(
                "read_reply",
                json!({"correlation_id":id(8),"ok":true,"value":{"paused":false},"snapshot":1}),
            );
        }

        /// Run the adapter dispatch pump and return the dispatched action IDs.
        fn pump(&mut self) -> Vec<String> {
            self.now += 1;
            self.session.pump_dispatch(self.now).unwrap();
            std::iter::from_fn(|| self.session.pop())
                .filter_map(|raw| {
                    let frame: Value = coglet_types::decode("surface-message", &raw)
                        .unwrap()
                        .deserialized()
                        .unwrap();
                    (frame["type"] == "act")
                        .then(|| frame["body"]["action"]["id"].as_str().unwrap().to_owned())
                })
                .collect()
        }

        fn with_gate<T>(&self, f: impl FnOnce(&mut SessionTaint) -> T) -> T {
            f(self.service.lock().unwrap().session_taint().unwrap())
        }

        fn events(&self) -> Vec<(Reason, Outcome)> {
            let events = self.journal.events.lock().unwrap();
            events.iter().map(|e| (e.reason, e.outcome)).collect()
        }
    }

    fn capabilities() -> Value {
        let catalog: Value = serde_json::from_slice(RAW).unwrap();
        let mut entries = Vec::new();
        for (name, resources) in catalog["entries"].as_object().unwrap() {
            let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],
                "exclusive":resources,"schemas":{}});
            for (op, spec) in catalog["operations"].as_object().unwrap() {
                if spec["entry"] != *name {
                    continue;
                }
                let direction = spec["direction"].as_str().unwrap();
                entry[format!("{direction}s")]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(op));
                let schema = if direction == "read" {
                    "output"
                } else {
                    "input"
                };
                entry["schemas"][op] = spec[schema].clone();
            }
            entries.push(entry);
        }
        json!({"revision":1,"clock":1100,"entries":entries,"correlation_id":id(2)})
    }

    const REFUSED: (Reason, Outcome) = (Reason::TaintedExternalWrite, Outcome::Rejected);

    #[test]
    fn runtime_dispatch_gate_blocks_tainted_exfiltration() {
        // Default off: the same read and write grants dispatch as before.
        let mut off = Fixture::new(&["game.move"], None);
        off.read_state();
        assert_eq!(off.pump(), [id(0)]);

        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        f.read_state();
        assert!(f.pump().is_empty());
        assert!(f.pump().is_empty());
        assert_eq!(f.events(), [REFUSED], "pump retries are not re-journaled");
        let direct = f
            .service
            .lock()
            .unwrap()
            .prepare_dispatch(&f.session, &id(0), f.now);
        assert!(direct.unwrap_err().starts_with("permission_denied"));
        assert!(f.with_gate(|gate| gate.declassify("state")));
        assert_eq!(f.pump(), [id(0)]);
        assert_eq!(f.events()[1], (Reason::Clean, Outcome::Allowed));

        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        f.read_state();
        assert!(f.pump().is_empty());
        let call = f
            .service
            .lock()
            .unwrap()
            .session_taint_call(S, &id(0))
            .unwrap();
        f.with_gate(|gate| gate.approve_out_of_band(&call));
        assert_eq!(f.pump(), [id(0)]);
        assert_eq!(
            f.events(),
            [REFUSED, (Reason::OutOfBandApproval, Outcome::Allowed)]
        );

        let mut f = Fixture::new(&["game.move"], Some(Mode::Observe));
        f.read_state();
        assert_eq!(f.pump(), [id(0)]);
        assert_eq!(
            f.events(),
            [(Reason::TaintedExternalWrite, Outcome::WouldReject)]
        );
    }

    #[test]
    fn runtime_dispatch_gate_taints_events_and_outcomes() {
        // An event that carries a sensitive read's value taints like the read.
        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        f.send(
            "event",
            json!({"source":S,"kind":"game.observation","seq":1,"logical_time":1200,
                "payload":{"query_id":id(6),"operation":"game.state","args":{},
                    "value":{"paused":false},"revision":1,"world_generation":1,"grant_epoch":1},
                "correlation_id":id(7)}),
        );
        assert!(f.pump().is_empty());
        assert_eq!(f.events(), [REFUSED]);

        // A successful result of a sensitive action taints the next write.
        let mut f = Fixture::new(&["game.helper_spawn", "game.move"], Some(Mode::Enforce));
        // Hold the second call back until the first one's result has arrived.
        f.now += 1;
        f.service
            .lock()
            .unwrap()
            .prepare_dispatch(&f.session, &id(0), f.now)
            .unwrap();
        f.send(
            "accept",
            json!({"id":id(0),"correlation_id":id(5),"accepted":true}),
        );
        f.send(
            "event",
            json!({"source":S,"kind":"action.outcome","seq":1,"logical_time":1500,
                "payload":{"id":id(0),"correlation_id":id(5),"status":"succeeded","result":{}},
                "correlation_id":id(5)}),
        );
        assert!(f.pump().is_empty());
        assert_eq!(f.events(), [(Reason::Clean, Outcome::Allowed), REFUSED]);
    }

    fn wal(f: &Fixture) -> Vec<u8> {
        std::fs::read(f.dir.path().join("state.wal")).unwrap()
    }

    /// The pump fails with the audit error, having sent and committed nothing.
    fn assert_audit_failure(f: &mut Fixture) {
        let before = wal(f);
        f.now += 1;
        assert_eq!(
            f.session.pump_dispatch(f.now).unwrap_err(),
            "session taint audit failed: journal unavailable"
        );
        assert!(f.session.pop().is_none());
        assert!(wal(f) == before);
    }

    #[test]
    fn runtime_dispatch_gate_fails_closed_on_a_failing_journal() {
        // A clean call: refused while the audit fails, dispatched on a retry.
        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        f.journal.fail.store(true, Ordering::SeqCst);
        assert_audit_failure(&mut f);
        assert_audit_failure(&mut f);
        f.journal.fail.store(false, Ordering::SeqCst);
        assert_eq!(f.pump(), [id(0)]);
        assert_eq!(f.events(), [(Reason::Clean, Outcome::Allowed)]);

        // An approval spent on a failed audit is gone: the host approves again.
        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        f.read_state();
        let call = f.service.lock().unwrap().session_taint_call(S, &id(0));
        let call = call.unwrap();
        f.with_gate(|gate| gate.approve_out_of_band(&call));
        f.journal.fail.store(true, Ordering::SeqCst);
        assert_audit_failure(&mut f);
        f.journal.fail.store(false, Ordering::SeqCst);
        assert!(f.pump().is_empty());
        assert_eq!(f.events(), [REFUSED]);
        f.with_gate(|gate| gate.approve_out_of_band(&call));
        assert_eq!(f.pump(), [id(0)]);
    }

    #[test]
    fn runtime_dispatch_gate_blocking_journal_stalls_the_runtime() {
        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        *f.journal.hold.lock().unwrap() = Some((entered_tx, release_rx));
        let before = wal(&f);
        let path = f.dir.path().join("state.wal");
        let service = f.service.clone();
        let watcher = std::thread::spawn(move || {
            entered
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap();
            // Every other caller of this runtime needs this lock.
            let stalled = service.try_lock().is_err();
            let during = std::fs::read(path).unwrap();
            release.send(()).unwrap();
            (stalled, during)
        });
        assert_eq!(f.pump(), [id(0)]);
        let (stalled, during) = watcher.join().unwrap();
        assert!(stalled);
        assert!(during == before, "nothing commits before the audit returns");
        assert!(wal(&f) != before);
    }

    #[test]
    fn runtime_dispatch_gate_journals_each_refused_call_once() {
        let mut f = Fixture::new(&["game.move", "game.move"], Some(Mode::Enforce));
        f.read_state();
        for _ in 0..3 {
            assert!(f.pump().is_empty());
            let other = f
                .service
                .lock()
                .unwrap()
                .prepare_dispatch(&f.session, &id(1), f.now);
            assert!(other.unwrap_err().starts_with("permission_denied"));
        }
        assert_eq!(f.events(), [REFUSED, REFUSED]);
    }

    #[test]
    fn runtime_dispatch_gate_taints_hosted_deliveries() {
        let hosted = format!(
            "surface:{}",
            digest(format!("coglet-hosted-surface-v1:{C}").as_bytes())
        );
        let mut f = Fixture::new(&["game.move"], Some(Mode::Enforce));
        f.service
            .lock()
            .unwrap()
            .deliver_event(&json!({"source":hosted,"kind":"game.observation","seq":1,
                "logical_time":1200,
                "payload":{"query_id":id(6),"operation":"game.state","args":{},
                    "value":{"paused":false},"revision":1,"world_generation":1,"grant_epoch":1},
                "correlation_id":id(7)}))
            .unwrap();
        assert!(f.pump().is_empty());
        assert_eq!(f.events(), [REFUSED]);

        let f = Fixture::new(&["game.helper_spawn"], Some(Mode::Enforce));
        {
            let mut service = f.service.lock().unwrap();
            assert_eq!(service.take_dispatches(f.now).unwrap().len(), 1);
            assert!(service.session_taint().unwrap().taint_labels().is_empty());
            service
                .deliver_outcome(
                    &json!({"id":id(0),"correlation_id":id(5),"status":"succeeded","result":{}}),
                    f.now,
                )
                .unwrap();
        }
        assert!(f.with_gate(|gate| gate.taint_labels().contains("helper")));
    }
}
