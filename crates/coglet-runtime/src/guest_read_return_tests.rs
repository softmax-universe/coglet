//! Executable synthetic selected-query conformance over real staged guest IO.
use super::*;
use crate::{
    GuestReadOrigin, GuestReadReturnBoundary, GuestReadReturnCancellation, GuestReadReturnRelease,
};
use std::sync::atomic::{AtomicU64, Ordering};

type Sink = Arc<Mutex<Vec<(GuestReadOrigin, Value)>>>;

#[derive(Default)]
struct Policy {
    allowed: bool,
    incarnation: u64,
}
struct Boundary {
    policy: Arc<Mutex<Policy>>,
    incarnation: u64,
    sink: Sink,
    before_release: Option<Box<dyn FnOnce() + Send>>,
}
impl GuestReadReturnBoundary for Boundary {
    fn with_authorized_consumer(
        &mut self,
        origin: &GuestReadOrigin,
        release: &mut GuestReadReturnRelease<'_>,
    ) {
        if let Some(hook) = self.before_release.take() {
            hook();
        }
        // Synthetic product policy only; not a production enrollment wrapper.
        // Hold the SAME lock across fresh check and consumer disclosure.
        let policy = self.policy.lock().unwrap();
        if !policy.allowed || policy.incarnation != self.incarnation {
            return;
        }
        let sink = self.sink.clone();
        let mut consumer = |value: &Value| {
            sink.lock().unwrap().push((origin.clone(), value.clone()));
        };
        release(&mut consumer);
        release(&mut consumer); // An ill-behaved boundary cannot duplicate delivery.
    }
}

struct Harness {
    dir: tempfile::TempDir,
    setup: Value,
    catalog: TrustedExtensionCatalog,
    service: Arc<Mutex<RuntimeService>>,
    adapter: SurfaceSession,
    policy: Arc<Mutex<Policy>>,
    sink: Sink,
}
impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = build_fixture_with_query(false, SURFACE, false, true);
        let service = service(&dir.path().join("wal"), &setup, catalog.clone());
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        let frame: Value = coglet_types::decode_profile(&adapter.pop().unwrap())
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(frame["type"], "read");
        assert_eq!(
            frame["body"]["args"],
            json!({"owner":"synthetic-owner",
            "source_epoch":"1".repeat(32),"item_id":"synthetic-item"})
        );
        assert!(adapter.pop().is_none());
        Self {
            dir,
            setup,
            catalog,
            service,
            adapter,
            policy: Arc::new(Mutex::new(Policy {
                allowed: true,
                incarnation: 1,
            })),
            sink: Arc::new(Mutex::new(Vec::new())),
        }
    }
    fn origin(&self) -> GuestReadOrigin {
        GuestReadOrigin {
            coglet: OWNER.into(),
            surface: SURFACE.into(),
            read_id: "a".repeat(32),
            correlation_id: "b".repeat(32),
            capability: OP.into(),
            deadline: 500_000,
            owner: "synthetic-owner".into(),
            source_epoch: "1".repeat(32),
            item_id: "synthetic-item".into(),
        }
    }
    fn boundary(&self, hook: Option<Box<dyn FnOnce() + Send>>) -> Box<dyn GuestReadReturnBoundary> {
        Box::new(Boundary {
            policy: self.policy.clone(),
            incarnation: 1,
            sink: self.sink.clone(),
            before_release: hook,
        })
    }
    fn register(&self) -> GuestReadReturnCancellation {
        self.service
            .lock()
            .unwrap()
            .register_guest_read_return(self.origin(), self.boundary(None))
            .unwrap()
    }
    fn answer(&mut self) {
        reply(&mut self.adapter, answer());
    }
    fn assert_no_native(&self) {
        assert!(self.sink.lock().unwrap().is_empty());
        assert!(self.service.lock().unwrap().guest_read_returns.is_empty());
    }
    fn assert_single_guest(&self, ok: bool) {
        let locked = self.service.lock().unwrap();
        let messages = inbox(&locked);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["event"]["payload"]["ok"], ok);
        assert!(locked.state.guest_read_attempts.is_empty());
    }
}
fn answer() -> Value {
    json!({"owner":"synthetic-owner", "source_epoch":"1".repeat(32),
        "answer":"SYNTHETIC PRIVATE CANARY"})
}

#[test]
fn guest_read_return_exact_original_once_no_second_observation_or_export() {
    let mut h = Harness::new();
    let _cancel = h.register();
    h.answer();
    h.assert_single_guest(true);
    let locked = h.service.lock().unwrap();
    let guest_payload = inbox(&locked)[0]["event"]["payload"].clone();
    assert_eq!(
        *h.sink.lock().unwrap(),
        vec![(h.origin(), guest_payload.clone())]
    );
    assert_eq!(guest_payload["value"], answer());
    assert!(guest_payload["value"].get("item_id").is_none());
    assert!(locked.guest_read_returns.is_empty());
    assert!(locked.records().is_empty());
    assert!(locked.receiver_read("/data/inbox.jsonl", 0, 65536).is_err());
    assert!(locked.receiver_read("@step/0", 0, 65536).is_err());
    assert_eq!(locked.log_highwater(), 0);
    // The only durable schema remains the original ServiceState: no return
    // queue, boundary or new answer-bearing event has entered the WAL.
    let state = serde_json::to_value(&locked.state).unwrap();
    assert!(state.get("guest_read_returns").is_none());
    assert_eq!(locked.queued(), 1); // existing guest inbox wake only
    drop(locked);
    h.answer(); // duplicate adapter reply: no callback and no second wake
    h.assert_single_guest(true);
    assert_eq!(h.sink.lock().unwrap().len(), 1);
    assert!(h.adapter.take_read_result(OWNER, 0).is_none());
    h.adapter.pump_dispatch(0).unwrap();
    assert!(h.adapter.pop().is_none()); // no resampling despite another pump
    assert_eq!(h.sink.lock().unwrap().len(), 1);
    assert!(
        h.service
            .lock()
            .unwrap()
            .register_guest_read_return(h.origin(), h.boundary(None))
            .is_err()
    ); // no history consumer
}

#[test]
fn guest_read_return_unregistered_reveals_nothing() {
    let mut h = Harness::new();
    h.answer();
    h.assert_single_guest(true);
    h.assert_no_native();
    assert!(h.adapter.take_read_result(OWNER, 0).is_none());
}

#[test]
fn guest_read_return_foreign_reply_correlation_cannot_consume_original() {
    let mut h = Harness::new();
    let _cancel = h.register();
    let raw = cbor(&json!({"type":"read_reply","body":{
        "correlation_id":"c".repeat(32),"ok":true,"snapshot":9,"value":answer()}}))
    .unwrap();
    assert_eq!(h.adapter.send(&raw, 0), -2); // public ingress disconnects forged reply
    assert!(h.sink.lock().unwrap().is_empty());
    assert!(inbox(&h.service.lock().unwrap()).is_empty());
    let mut successor = session(&h.service, 2);
    successor.pump_dispatch(0).unwrap();
    h.assert_single_guest(false);
    h.assert_no_native();
    assert!(successor.pop().is_none());
}

#[test]
fn guest_read_return_forged_origin_and_duplicate_registration_refused() {
    let h = Harness::new();
    for field in [
        "coglet",
        "surface",
        "read",
        "correlation",
        "capability",
        "deadline",
        "owner",
        "epoch",
        "item",
    ] {
        let mut origin = h.origin();
        match field {
            "coglet" => origin.coglet = "coglet:".to_owned() + "c".repeat(64).as_str(),
            "surface" => origin.surface = "surface:".to_owned() + "c".repeat(64).as_str(),
            "read" => origin.read_id = "c".repeat(32),
            "correlation" => origin.correlation_id = "c".repeat(32),
            "capability" => origin.capability = "fixture.other".into(),
            "deadline" => origin.deadline += 1,
            "owner" => origin.owner = "foreign-owner".into(),
            "epoch" => origin.source_epoch = "2".repeat(32),
            "item" => origin.item_id = "foreign-item".into(),
            _ => unreachable!(),
        }
        assert!(
            h.service
                .lock()
                .unwrap()
                .register_guest_read_return(origin, h.boundary(None))
                .is_err(),
            "{field}"
        );
    }
    let cancel = h.register();
    assert!(
        h.service
            .lock()
            .unwrap()
            .register_guest_read_return(h.origin(), h.boundary(None))
            .is_err()
    );
    cancel.cancel();
    assert!(
        h.service
            .lock()
            .unwrap()
            .register_guest_read_return(h.origin(), h.boundary(None))
            .is_err()
    ); // no replacement/ABA
    assert!(h.sink.lock().unwrap().is_empty());
}

#[test]
fn guest_read_return_product_fresh_denial_and_owner_aba() {
    for aba in [false, true] {
        let mut h = Harness::new();
        let _cancel = h.register();
        {
            let mut policy = h.policy.lock().unwrap();
            policy.allowed = false;
            if aba {
                policy.incarnation += 1;
                policy.allowed = true;
            }
        }
        h.answer();
        h.assert_no_native();
        h.assert_single_guest(true); // product refusal doesn't alter guest ABI
    }
}

#[test]
fn guest_read_return_cancel_and_drop_are_irreversible() {
    for drop_handle in [false, true] {
        let mut h = Harness::new();
        let cancel = h.register();
        if drop_handle {
            drop(cancel);
        } else {
            cancel.cancel();
        }
        h.answer();
        h.assert_no_native();
        h.assert_single_guest(true);
    }
}

#[test]
fn guest_read_return_mismatched_response_owner_epoch_and_adapter_error_have_no_value() {
    for mode in ["owner", "epoch", "schema", "error"] {
        let mut h = Harness::new();
        let _cancel = h.register();
        let mut value = answer();
        match mode {
            "owner" => value["owner"] = json!("foreign-owner"),
            "epoch" => value["source_epoch"] = json!("2".repeat(32)),
            "schema" => value["extra"] = json!("private detail"),
            "error" => {}
            _ => unreachable!(),
        }
        if mode == "error" {
            send(
                &mut h.adapter,
                "read_reply",
                json!({"correlation_id":"b".repeat(32),
                "ok":false,"error":{"code":"unavailable","message":"PRIVATE ERROR",
                    "retryable":false}}),
            );
        } else {
            reply(&mut h.adapter, value);
        }
        h.assert_no_native();
        h.assert_single_guest(mode == "owner" || mode == "epoch");
        if mode == "error" || mode == "schema" {
            let payload = inbox(&h.service.lock().unwrap())[0]["event"]["payload"].clone();
            assert!(payload.get("value").is_none());
            assert_eq!(payload["error"]["message"], "Guest read unavailable");
        }
    }
}

#[test]
fn guest_read_return_runtime_revoke_and_epoch_aba() {
    for aba in [false, true] {
        let mut h = Harness::new();
        let _cancel = h.register();
        grant(&mut h.adapter, 2, json!([]));
        if aba {
            grant(&mut h.adapter, 3, json!([OP]));
        }
        h.adapter.pump_dispatch(0).unwrap();
        h.assert_no_native();
        h.assert_single_guest(false);
        h.answer(); // original late reply must not revive registration
        h.assert_no_native();
    }
}

#[test]
fn guest_read_return_expired_original_is_sanitized_not_resampled() {
    let mut h = Harness::new();
    let _cancel = h.register();
    h.service.lock().unwrap().test_clock_sample =
        Some(Arc::new(|| Ok(("guest-read-test".into(), 500_000))));
    h.adapter.pump_dispatch(500_000).unwrap();
    h.assert_no_native();
    h.assert_single_guest(false);
    assert!(h.adapter.pop().is_none());
    h.answer();
    h.assert_no_native();
}

#[test]
fn guest_read_return_final_fence_after_guest_durability_and_inside_product_boundary() {
    for mode in ["gate", "expiry", "cancel"] {
        let mut h = Harness::new();
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        h.adapter = h.adapter.with_output_gate(gate.clone());
        let clock = Arc::new(AtomicU64::new(0));
        let sample = clock.clone();
        h.service.lock().unwrap().test_clock_sample = Some(Arc::new(move || {
            Ok(("guest-read-test".into(), sample.load(Ordering::SeqCst)))
        }));
        // Called only after the original guest reply has become durable; a
        // boundary delayed by product checks must NOT use the earlier decision.
        let holder = Arc::new(Mutex::new(None::<GuestReadReturnCancellation>));
        let cancel_holder = holder.clone();
        let hook = Box::new(move || match mode {
            "gate" => {
                gate.revoke().unwrap();
            }
            "expiry" => clock.store(500_000, Ordering::SeqCst),
            "cancel" => cancel_holder.lock().unwrap().as_ref().unwrap().cancel(),
            _ => unreachable!(),
        });
        let cancel = h
            .service
            .lock()
            .unwrap()
            .register_guest_read_return(h.origin(), h.boundary(Some(hook)))
            .unwrap();
        *holder.lock().unwrap() = Some(cancel);
        h.answer();
        h.assert_single_guest(true);
        h.assert_no_native();
    }
}

#[test]
fn guest_read_return_restart_discards_registration_and_never_replays_or_resamples() {
    for completed in [false, true] {
        let mut h = Harness::new();
        let _cancel = h.register();
        if completed {
            h.answer();
        }
        let sink = h.sink.clone();
        let path = h.dir.path().join("wal");
        drop(h.adapter);
        drop(h.service);
        let reopened = service(&path, &h.setup, h.catalog);
        let mut adapter = session(&reopened, 2);
        adapter.pump_dispatch(0).unwrap();
        assert!(adapter.pop().is_none());
        let locked = reopened.lock().unwrap();
        assert!(locked.guest_read_returns.is_empty());
        assert_eq!(inbox(&locked).len(), 1);
        assert_eq!(inbox(&locked)[0]["event"]["payload"]["ok"], completed);
        assert_eq!(sink.lock().unwrap().len(), usize::from(completed));
        drop(locked);
        assert!(adapter.take_read_result(OWNER, 0).is_none());
    }
}

#[test]
fn guest_read_return_adds_no_durable_state_files_logs_events_or_history() {
    let mut registered = Harness::new();
    let mut unregistered = Harness::new();
    let baseline = |h: &Harness| {
        let locked = h.service.lock().unwrap();
        (
            serde_json::to_value(&locked.state).unwrap(),
            locked.store.records().to_vec(),
            std::fs::read(h.dir.path().join("wal")).unwrap(),
        )
    };
    let before_a = baseline(&registered);
    let before_b = baseline(&unregistered);
    let _cancel = registered.register();
    assert_eq!(baseline(&registered), before_a); // registration writes NOTHING
    registered.answer();
    unregistered.answer();
    let a = registered.service.lock().unwrap();
    let b = unregistered.service.lock().unwrap();
    let mut state_a = serde_json::to_value(&a.state).unwrap();
    let mut state_b = serde_json::to_value(&b.state).unwrap();
    // Independent staged-Wasm prefixes may have different existing chain heads.
    // Assert each exact prefix is preserved; compare the complete terminal delta
    // relative to those heads rather than claiming cross-run journal equality.
    for (state, before) in [(&mut state_a, &before_a), (&mut state_b, &before_b)] {
        assert_eq!(
            state["runtime"]["previous"],
            before.0["runtime"]["previous"]
        );
        assert_eq!(
            state["staged_boundary"]["runtime"]["previous"],
            before.0["runtime"]["previous"]
        );
        state["runtime"]["previous"] = Value::Null;
        state["staged_boundary"]["runtime"]["previous"] = Value::Null;
    }
    assert_eq!(state_a, state_b);
    assert_eq!(a.store.records(), before_a.1);
    assert_eq!(b.store.records(), before_b.1);
    assert!(
        std::fs::read(registered.dir.path().join("wal"))
            .unwrap()
            .starts_with(&before_a.2)
    );
    assert!(
        std::fs::read(unregistered.dir.path().join("wal"))
            .unwrap()
            .starts_with(&before_b.2)
    );
    assert_eq!(a.log_highwater(), b.log_highwater());
    assert_eq!(a.log_highwater(), 0);
    let names = |dir: &Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(registered.dir.path()), names(unregistered.dir.path()));
}

#[test]
fn guest_read_return_crash_during_prepared_release_has_no_recovered_consumer() {
    const CHILD_WAL: &str = "COGLET_GUEST_RETURN_CRASH_WAL";
    let (setup, _, catalog) = build_fixture_with_query(false, SURFACE, false, true);
    if let Some(path) = std::env::var_os(CHILD_WAL) {
        let service = service(Path::new(&path), &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();
        struct Never;
        impl GuestReadReturnBoundary for Never {
            fn with_authorized_consumer(
                &mut self,
                _: &GuestReadOrigin,
                _: &mut GuestReadReturnRelease<'_>,
            ) {
                std::process::exit(72); // fail if invoked before terminal durability
            }
        }
        let origin = GuestReadOrigin {
            coglet: OWNER.into(),
            surface: SURFACE.into(),
            read_id: "a".repeat(32),
            correlation_id: "b".repeat(32),
            capability: OP.into(),
            deadline: 500_000,
            owner: "synthetic-owner".into(),
            source_epoch: "1".repeat(32),
            item_id: "synthetic-item".into(),
        };
        let _cancel = service
            .lock()
            .unwrap()
            .register_guest_read_return(origin, Box::new(Never))
            .unwrap();
        let encodes = std::sync::atomic::AtomicUsize::new(0);
        service.lock().unwrap().store.during_encode = Some(Box::new(move || {
            if encodes.fetch_add(1, Ordering::SeqCst) == 1 {
                std::process::exit(71);
            }
        }));
        reply(&mut adapter, answer());
        panic!("prepared release not reached");
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "execution::guest_read_tests::originating_return::guest_read_return_crash_during_prepared_release_has_no_recovered_consumer"])
        .env(CHILD_WAL, &path).output().unwrap();
    assert_eq!(child.status.code(), Some(71), "{child:?}");
    {
        let wal = DurableStore::open(&path).unwrap();
        assert_eq!(
            wal.state().unwrap()["guest_read_preparations"]["a".repeat(32)]["value"],
            answer()
        );
        assert!(wal.state().unwrap().get("guest_read_returns").is_none());
    }
    let reopened = service(&path, &setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    assert!(locked.guest_read_returns.is_empty());
    let payload = inbox(&locked)[0]["event"]["payload"].clone();
    assert_eq!(
        payload,
        guest_read::failure(&json!("a".repeat(32)), "unavailable")
    );
}
