//! Component tests for the runtime's private speech admission fence and the
//! ownership provenance stored in queued leases / heard barriers (ADR-0038
//! runtime half). They drive the real `RuntimeService::record_surface_event`,
//! the real transfer prepare/ack/commit state machine, adapter session refresh
//! and WAL reopen. They are component tests, not the authenticated-receiver or
//! router-saga acceptance tests the ADR lists.
use super::*;
use crate::{SurfaceBinding, SurfaceSession};
use coglet_proto::private_ownership::{Ack, Commit, Preparation, Role, Terms};
use iroh::SecretKey;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

const ITEM: &str = "44444444444444444444444444444444";
const NOW: u64 = 130;

fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(&[n; 32])
}
fn id(prefix: &str, n: u8) -> String {
    format!("{prefix}:{}", key(n).public())
}
fn src() -> String {
    id("surface", 70)
}
fn frame(kind: &str, body: Value) -> Vec<u8> {
    cbor(&json!({"type":kind,"body":body})).unwrap()
}
fn event(kind: &str, seq: u64, payload: Value) -> Value {
    json!({"source":src(),"seq":seq,"logical_time":1200+seq,"kind":kind,
        "payload":payload,"correlation_id":"6".repeat(32)})
}
fn start(seq: u64) -> Value {
    event(
        "speech.start",
        seq,
        json!({"utterance":format!("{seq:032x}"),"position_ms":0}),
    )
}
fn position(seq: u64) -> Value {
    event(
        "speech.position",
        seq,
        json!({"stream":"a".repeat(32),"chunk":0,"item":ITEM,"played_ms":seq*10,
            "position_ms":seq*10,"state":"playing"}),
    )
}
fn kinds(list: &[&str]) -> Vec<String> {
    list.iter().map(|k| (*k).to_owned()).collect()
}
fn denied<T: std::fmt::Debug>(result: Result<T>) {
    assert_eq!(result.unwrap_err(), "permission_denied");
}

fn setup(coglet: &str) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(coglet);
    setup["manifest"]["subscriptions"] = json!(["speech.position", "speech.start"]);
    setup["initial_actions"] = json!([{"coglet":coglet,"id":ITEM,"capability":"speech.speak_chunk",
        "args":{"stream":"a".repeat(32),"chunk":0,"text":"hello","final":true},
        "deadline":50_000_000,"correlation_id":"5".repeat(32)}]);
    setup["initial_effect_ids"]["actions"] = json!([ITEM]);
    setup
}

/// One coglet's durable service over a real WAL, reopenable.
struct Node {
    dir: tempfile::TempDir,
    coglet: String,
    setup: Value,
    clock: Arc<AtomicU64>,
    service: Option<Arc<Mutex<RuntimeService>>>,
}
impl Node {
    fn new(coglet: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let setup = setup(coglet);
        let clock = Arc::new(AtomicU64::new(NOW));
        let service = Self::open(&dir, &setup, &clock);
        Self {
            dir,
            coglet: coglet.into(),
            setup,
            clock,
            service: Some(service),
        }
    }
    fn open(
        dir: &tempfile::TempDir,
        setup: &Value,
        clock: &Arc<AtomicU64>,
    ) -> Arc<Mutex<RuntimeService>> {
        let mut service =
            RuntimeService::open(&dir.path().join("runtime.wal"), setup, 128).unwrap();
        let sample = clock.clone();
        service.test_clock_sample = Some(Arc::new(move || {
            Ok(("test-boot".into(), sample.load(Ordering::SeqCst)))
        }));
        Arc::new(Mutex::new(service))
    }
    fn owner(coglet: &str, owned: &[&str]) -> Self {
        let node = Self::new(coglet);
        node.lock()
            .private_provision_owner(&src(), kinds(owned), Default::default())
            .unwrap();
        node
    }
    fn lock(&self) -> MutexGuard<'_, RuntimeService> {
        self.service.as_ref().unwrap().lock().unwrap()
    }
    /// Process-style restart over the same WAL: nothing but durable bytes.
    fn reopen(&mut self) {
        // Every link holding the old service must already be dropped.
        let old = self.service.take().unwrap();
        assert_eq!(Arc::strong_count(&old), 1, "drop sessions before restart");
        drop(old);
        self.service = Some(Self::open(&self.dir, &self.setup, &self.clock));
    }
    /// Fresh adapter link with grant epoch `epoch` (must exceed the service's
    /// current adapter epoch for the source). `playback` also accepts the
    /// speak dispatch so `speech.position` has an owner.
    fn connect(&self, epoch: u64, playback: bool) -> SurfaceSession {
        let coglet = &self.coglet;
        let mut session = SurfaceSession::with_service(
            SurfaceBinding::new(src(), vec![coglet.clone()]).unwrap(),
            self.service.clone().unwrap(),
        )
        .unwrap();
        let entry = |name: &str,
                     events: Value,
                     reads: Value,
                     actions: Value,
                     ex: Value,
                     sch: Value| {
            json!({"name":name,"events":events,"reads":reads,"actions":actions,"exclusive":ex,"schemas":sch})
        };
        let speech = "https://coglet.dev/spec/messages/speech.schema.json#/$defs/";
        for (kind, body) in [
            (
                "hello",
                json!({"surface":src(),"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
            ),
            (
                "capabilities",
                json!({"revision":1,"clock":1000,"entries":[
                entry("speech.control",
                    json!(["speech.position","speech.start"]), json!([]),
                    json!(["speech.speak_chunk"]), json!(["audio.mic","audio.speaker"]),
                    json!({"speech.position":format!("{speech}speech-position"),
                        "speech.start":format!("{speech}speech-start"),
                        "speech.speak_chunk":format!("{speech}speak-chunk")})),
                entry("speech.history", json!([]), json!(["speech.heard"]), json!([]), json!([]),
                    json!({"speech.heard":format!("{speech}heard-record")}))
            ],"correlation_id":"2".repeat(32)}),
            ),
            (
                "grants",
                json!({"epoch":epoch,"entries":[{"coglet":coglet,
                "operations":["speech.position","speech.start","speech.heard","speech.speak_chunk"],
                "resources":["audio.mic","audio.speaker"],"expires":100_000_000}],
                "correlation_id":"3".repeat(32)}),
            ),
        ] {
            assert_eq!(session.send(&frame(kind, body), 100), 0, "{kind}");
        }
        session.pop().unwrap();
        if playback {
            let mut guard = self.lock();
            guard.prepare_dispatch(&session, ITEM, 110).unwrap();
            guard
                .record_surface_accept(
                    &session,
                    &json!({"id":ITEM,"correlation_id":"5".repeat(32),"accepted":true}),
                    120,
                )
                .unwrap();
        }
        session
    }
    fn admit(&self, session: &SurfaceSession, event: &Value) -> Result<Option<String>> {
        self.lock().record_surface_event(session, event, NOW)
    }
    fn next_epoch(&self) -> u64 {
        self.lock().surface_epoch(&src()) + 1
    }
    fn snapshot(&self) -> Value {
        serde_json::to_value(&self.lock().state).unwrap()
    }
}

fn lease_provenance(service: &RuntimeService) -> Vec<Value> {
    service
        .state
        .private_events
        .values()
        .map(|l| serde_json::to_value(&l.provenance).unwrap())
        .collect()
}
fn expect_provenance(coglet: &str, epoch: u64, kind: &str) -> Value {
    json!({"source":src(),"owner":coglet,"ownership_epoch":epoch,"kind":kind})
}

// --- admission fence --------------------------------------------------------

#[test]
fn admission_requires_explicit_current_owner_kind_binding_not_adapter_epoch() {
    let coglet = id("coglet", 10);
    // Absent, observer (even at a high epoch) and wrong-kind owner pins all
    // fail closed with the same bare refusal and leave the state untouched,
    // however new the adapter grant epoch is.
    type Pin = Box<dyn Fn(&mut RuntimeService)>;
    let pins: Vec<(&str, Pin)> = vec![
        ("absent", Box::new(|_| {})),
        (
            "observer",
            Box::new(|s| s.private_provision_observer(&src(), 40).unwrap()),
        ),
        (
            "owner of other kind",
            Box::new(|s| {
                s.private_provision_owner(&src(), kinds(&["speech.position"]), Default::default())
                    .unwrap()
            }),
        ),
    ];
    for (name, pin) in pins {
        let node = Node::new(&coglet);
        pin(&mut node.lock());
        let session = node.connect(900, false);
        let before = node.snapshot();
        denied(node.admit(&session, &start(1)));
        assert_eq!(node.snapshot(), before, "{name}: refusal must not mutate");
        assert!(node.lock().state.private_events.is_empty(), "{name}");
        assert!(!node.lock().state.surface_sequences.contains_key(&src()));
    }
    // Owner of the exact kind with NO actor binding is sufficient to admit:
    // actor bindings are export-only. Provenance is the binding's, not the
    // adapter's (adapter epoch 900, ownership epoch 1).
    let node = Node::owner(&coglet, &["speech.start"]);
    let session = node.connect(900, false);
    node.admit(&session, &start(1)).unwrap();
    let guard = node.lock();
    assert_eq!(
        lease_provenance(&guard),
        vec![expect_provenance(&coglet, 1, "speech.start")]
    );
    let persisted = &guard.store.state().unwrap()["private_events"];
    let lease = persisted.as_object().unwrap().values().next().unwrap();
    assert_eq!(lease["epoch"], 900);
    assert_eq!(lease["provenance"]["ownership_epoch"], 1);
}

#[test]
fn heard_barrier_stores_provenance_and_refuses_unclassified_or_stale_reads() {
    let coglet = id("coglet", 10);
    let node = Node::owner(&coglet, &["speech.position", "speech.start"]);
    let session = node.connect(3, true);
    let heard = node.admit(&session, &position(1)).unwrap().unwrap();
    let want = expect_provenance(&coglet, 1, "speech.position");
    {
        let guard = node.lock();
        let pending = &guard.state.heard_pending[&heard];
        assert_eq!(serde_json::to_value(&pending.provenance).unwrap(), want);
        assert_eq!(pending.epoch, 3);
        assert_eq!(
            guard.store.state().unwrap()["heard_pending"][&heard]["provenance"],
            want
        );
    }
    let read = json!({"item":ITEM,"played_ms":10,"text":"hello"});
    // Legacy/unclassified heard barrier: refused, never materialized.
    let classified = node.lock().state.heard_pending[&heard].provenance.clone();
    node.lock()
        .state
        .heard_pending
        .get_mut(&heard)
        .unwrap()
        .provenance = None;
    let mut guard = node.lock();
    denied(guard.record_heard_read(&session, &heard, &read, 1, NOW));
    assert!(guard.state.staged_boundary.is_none());
    guard.expire_private_events(NOW).unwrap();
    assert!(
        guard.state.heard_pending.is_empty(),
        "delivery sweep drops it"
    );
    // A classified barrier whose ownership epoch is no longer current is stale
    // even though the adapter epoch is unchanged.
    guard.state.heard_pending.insert(
        heard.clone(),
        serde_json::from_value(json!({"surface":src(),"epoch":3,"item":ITEM,"played":10,
            "stopped":false,"expires":100_000_000,"provenance":classified}))
        .unwrap(),
    );
    guard.state.private_bindings.get_mut(&src()).unwrap().epoch = 9;
    denied(guard.record_heard_read(&session, &heard, &read, 1, NOW));
    guard.expire_private_events(NOW).unwrap();
    assert!(guard.state.heard_pending.is_empty());
    assert!(guard.state.staged_boundary.is_none());
}

#[test]
fn heard_read_materializes_only_for_current_owner_provenance() {
    let coglet = id("coglet", 10);
    let node = Node::owner(&coglet, &["speech.position"]);
    let session = node.connect(3, true);
    let heard = node.admit(&session, &position(1)).unwrap().unwrap();
    let read = json!({"item":ITEM,"played_ms":10,"text":"hello"});
    node.lock()
        .record_heard_read(&session, &heard, &read, 1, NOW)
        .unwrap();
    let guard = node.lock();
    assert!(guard.state.heard_pending.is_empty());
    assert_eq!(
        guard.state.staged_boundary.as_ref().unwrap().changes.len(),
        1
    );
}

#[test]
fn delivery_boundary_drops_unclassified_speech_and_keeps_nonspeech() {
    let coglet = id("coglet", 10);
    let node = Node::owner(&coglet, &["speech.start"]);
    let session = node.connect(3, false);
    node.admit(&session, &start(1)).unwrap();
    {
        let mut guard = node.lock();
        // Legacy leased speech, legacy unleased speech and a nonspeech lease.
        for (seq, kind, leased) in [
            (2, "speech.start", true),
            (3, "speech.start", false),
            (4, "game.observation", true),
        ] {
            let ev = json!({"source":src(),"seq":seq,"logical_time":1100,"kind":kind,"payload":{},"correlation_id":"6".repeat(32)});
            let ordinal = guard.state.router.enqueue(ev.clone()).unwrap();
            if leased {
                guard.state.private_events.insert(
                    ordinal,
                    serde_json::from_value(json!({"surface":src(),"epoch":3,
                        "expires":100_000_000,"event":ev}))
                    .unwrap(),
                );
            }
        }
        assert_eq!(guard.queued(), 4);
        guard.expire_private_events(NOW).unwrap();
        let kept: Vec<_> = guard
            .state
            .router
            .entries()
            .map(|(_, e)| {
                (
                    e["seq"].as_u64().unwrap(),
                    e["kind"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            kept,
            vec![
                (1, "speech.start".to_owned()),
                (4, "game.observation".to_owned())
            ]
        );
        assert_eq!(guard.state.private_events.len(), 2);
        // The committed WAL agrees with memory.
        assert_eq!(
            guard.store.state().unwrap()["private_events"]
                .as_object()
                .unwrap()
                .len(),
            2
        );
    }
}

// --- transfer purge / fence --------------------------------------------------

struct Saga {
    hub: SecretKey,
    runtime: SecretKey,
    prep: Preparation,
}
impl Saga {
    fn new(old: &str, new: &str, epochs: (u64, u64), kinds_: &[&str], tag: &str) -> Self {
        let (hub, runtime) = (key(1), key(2));
        let terms = Terms {
            router: hub.public().to_string(),
            source: src(),
            transfer_id: tag.repeat(16),
            old_coglet: old.into(),
            new_coglet: new.into(),
            old_runtime: runtime.public().to_string(),
            new_runtime: runtime.public().to_string(),
            old_delegation_generation: 1,
            new_delegation_generation: 1,
            old_epoch: epochs.0,
            new_epoch: epochs.1,
            event_kinds: kinds(kinds_),
        };
        let prep = Preparation::sign(terms, &hub).unwrap();
        Self { hub, runtime, prep }
    }
    fn prepare(&self, node: &Node, role: Role) -> Ack {
        let mut guard = node.lock();
        guard.private_pin_transfer(&self.prep).unwrap();
        guard.private_prepare(role, &self.prep).unwrap();
        let ack = Ack::sign(&self.prep, &self.runtime).unwrap();
        guard
            .private_acknowledge(&self.prep, &ack, &self.runtime.public().to_string())
            .unwrap();
        ack
    }
    fn commit(&self, node: &Node, ack: &Ack) {
        let commit = Commit::sign(&self.prep, std::slice::from_ref(ack), &self.hub).unwrap();
        node.lock()
            .private_commit(&self.hub.public().to_string(), &commit)
            .unwrap();
    }
}

#[test]
fn prepare_purges_both_participants_and_newer_grant_epochs_cannot_reopen() {
    let (a, b) = (id("coglet", 10), id("coglet", 11));
    let old = Node::owner(&a, &["speech.position", "speech.start"]);
    let new = Node::new(&b);
    new.lock().private_provision_observer(&src(), 1).unwrap();
    let stale = old.connect(5, true);
    old.admit(&stale, &start(1)).unwrap();
    let heard = old.admit(&stale, &position(2)).unwrap().unwrap();
    assert_eq!(old.lock().state.private_events.len(), 2);
    // The new participant holds legacy/unclassified queued, leased and heard
    // state (e.g. from a build before this fence). It is purged too.
    {
        let mut guard = new.lock();
        let ev = json!({"source":src(),"seq":1,"logical_time":1100,"kind":"speech.start","payload":{},"correlation_id":"6".repeat(32)});
        let ordinal = guard.state.router.enqueue(ev.clone()).unwrap();
        guard.state.private_events.insert(
            ordinal,
            serde_json::from_value(
                json!({"surface":src(),"epoch":1,"expires":100_000_000,"event":ev}),
            )
            .unwrap(),
        );
        guard.state.heard_pending.insert(
            "legacy".into(),
            serde_json::from_value(json!({"surface":src(),"epoch":1,"item":ITEM,"played":1,
                "stopped":false,"expires":100_000_000}))
            .unwrap(),
        );
        guard.state.surface_epochs.insert(src(), 1);
        guard.state.surface_sequences.insert(src(), (1, 1100));
        assert_eq!(guard.queued(), 1);
    }
    let records_before = old.lock().store.records().to_vec();
    let saga = Saga::new(&a, &b, (1, 2), &["speech.start"], "a1");
    let (ack_old, ack_new) = (saga.prepare(&old, Role::Old), saga.prepare(&new, Role::New));
    for node in [&old, &new] {
        let guard = node.lock();
        assert!(guard.state.private_events.is_empty());
        assert!(guard.state.heard_pending.is_empty());
        assert_eq!(guard.queued(), 0);
        assert_eq!(
            guard.store.state().unwrap()["private_events"],
            json!({}),
            "purge is durable"
        );
    }
    assert_eq!(
        old.lock().store.records(),
        records_before,
        "journal untouched"
    );
    assert_eq!(
        old.lock().surface_epoch(&src()),
        6,
        "old adapter links fenced"
    );
    // Pending on both: a link with a newer grant epoch than anything seen is
    // still refused, for the old owner and the not-yet-active new owner.
    for node in [&old, &new] {
        let fresh = node.connect(node.next_epoch() + 20, false);
        denied(node.admit(&fresh, &start(10)));
    }
    // The pre-prepare session's heard barrier was purged: no read completes.
    old.lock()
        .record_heard_read(
            &stale,
            &heard,
            &json!({"item":ITEM,"played_ms":20,"text":"x"}),
            1,
            NOW,
        )
        .unwrap_err();
    saga.commit(&old, &ack_old);
    saga.commit(&new, &ack_new);
    // Old owner is a tombstone however fresh the adapter epoch is.
    let fresh = old.connect(old.next_epoch() + 20, false);
    denied(old.admit(&fresh, &start(11)));
    // The pre-prepare link is additionally stale at the adapter layer.
    old.admit(&stale, &start(11)).unwrap_err();
    // New owner: explicit Owner binding (no actor bound) admits only the
    // transferred kinds and records epoch TWO, not its adapter epoch.
    let session = new.connect(77, true);
    new.admit(&session, &start(2)).unwrap();
    assert_eq!(
        lease_provenance(&new.lock()),
        vec![expect_provenance(&b, 2, "speech.start")]
    );
    denied(new.admit(&session, &position(3)));
    let persisted = new.lock().store.state().unwrap()["private_events"].clone();
    let lease = persisted.as_object().unwrap().values().next().unwrap();
    assert_eq!(
        (
            lease["epoch"].clone(),
            lease["provenance"]["ownership_epoch"].clone()
        ),
        (json!(77), json!(2))
    );
}

#[test]
fn staged_heard_final_delivery_rechecks_classification_and_preserves_entered_prefix() {
    for mode in ["current", "legacy", "stale", "attempted"] {
        let a = id("coglet", 10);
        let node = Node::owner(&a, &["speech.position"]);
        let session = node.connect(5, true);
        let heard = node.admit(&session, &position(1)).unwrap().unwrap();
        node.lock()
            .record_heard_read(
                &session,
                &heard,
                &json!({"item":ITEM,"played_ms":10,"text":"private-staged"}),
                1,
                NOW,
            )
            .unwrap();
        let mut s = node.lock();
        let before = serde_json::to_value(&s.state.runtime).unwrap();
        let changes = s.state.staged_boundary.as_ref().unwrap().changes.clone();
        match mode {
            "legacy" => s.state.staged_heard_provenance.clear(),
            "stale" => s.state.private_bindings.get_mut(&src()).unwrap().epoch = 2,
            "attempted" => {
                // An entered prefix is immutable evidence, not a second delivery.
                s.state.runtime.unresolved_attempt = Some(json!({"events":[], "boundary":changes}));
                s.state.fenced_staged_prefix = Some(1);
                s.state
                    .staged_boundary
                    .as_mut()
                    .unwrap()
                    .runtime
                    .unresolved_attempt = s.state.runtime.unresolved_attempt.clone();
                s.state.staged_heard_provenance.clear();
            }
            _ => {}
        }
        s.expire_private_events(NOW).unwrap();
        if matches!(mode, "current" | "attempted") {
            assert_eq!(s.state.staged_boundary.as_ref().unwrap().changes, changes);
        } else {
            assert!(s.state.staged_boundary.is_none(), "{mode}");
            assert_eq!(serde_json::to_value(&s.state.runtime).unwrap(), before);
        }
    }
}

#[test]
fn prepare_retires_unentered_heard_boundary_not_historical_bytes() {
    let (a, b) = (id("coglet", 10), id("coglet", 11));
    let old = Node::owner(&a, &["speech.position", "speech.start"]);
    let session = old.connect(5, true);
    let heard = old.admit(&session, &position(1)).unwrap().unwrap();
    old.lock()
        .record_heard_read(
            &session,
            &heard,
            &json!({"item":ITEM,"played_ms":10,"text":"retire-private-text"}),
            1,
            NOW,
        )
        .unwrap();
    let (history, records) = {
        let s = old.lock();
        assert!(
            s.state
                .staged_boundary
                .as_ref()
                .unwrap()
                .runtime
                .files
                .files()
                .get(crate::heard::PATH)
                .is_some()
        );
        (
            serde_json::to_value(&s.state.runtime).unwrap(),
            s.store.records().to_vec(),
        )
    };
    Saga::new(&a, &b, (1, 2), &["speech.start"], "d4").prepare(&old, Role::Old);
    let mut s = old.lock();
    assert!(
        s.state
            .staged_boundary
            .as_ref()
            .is_none_or(|b| b.changes.iter().all(|c| c["method"] != "runtime.heard")),
        "unentered heard boundary must not survive preparation"
    );
    assert_eq!(serde_json::to_value(&s.state.runtime).unwrap(), history);
    assert_eq!(s.store.records(), records);
    // An unrelated wake cannot carry the retired transcript to a new guest entry.
    s.state
        .router
        .enqueue(json!({"source":a,"seq":500,"logical_time":1200,
        "kind":"runtime.timer","payload":{"id":"e".repeat(32),"at":1200},
        "correlation_id":"e".repeat(32)}))
        .unwrap();
    let mut context = old.setup["inputs"].clone();
    context["budgets"] = old.setup["manifest"]["budgets"].clone();
    let (inputs, _, _) = s.begin_attempt(&context).unwrap().unwrap();
    assert!(!inputs.to_string().contains("retire-private-text"));
}

#[test]
fn prepare_preserves_heard_boundary_already_entered_by_real_attempt() {
    struct Unknown;
    impl Engine for Unknown {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("unknown outcome".into())
        }
    }
    let (a, b) = (id("coglet", 10), id("coglet", 11));
    let node = Node::owner(&a, &["speech.position"]);
    let session = node.connect(5, true);
    let heard = node.admit(&session, &position(1)).unwrap().unwrap();
    node.lock()
        .record_heard_read(
            &session,
            &heard,
            &json!({"item":ITEM,"played_ms":10,"text":"entered-private-history"}),
            1,
            NOW,
        )
        .unwrap();
    let mut context = node.setup["inputs"].clone();
    context["budgets"] = node.setup["manifest"]["budgets"].clone();
    node.lock().run_next(&context, &mut Unknown).unwrap_err();
    let before = node.snapshot();
    assert_eq!(
        before["runtime"]["unresolved_attempt"]["boundary"][0]["method"],
        "runtime.heard"
    );
    assert_eq!(before["fenced_staged_prefix"], 1);
    let records = node.lock().store.records().to_vec();
    Saga::new(&a, &b, (1, 2), &["speech.position"], "e5").prepare(&node, Role::Old);
    let after = node.snapshot();
    assert_eq!(after["runtime"], before["runtime"]);
    assert_eq!(after["staged_boundary"], before["staged_boundary"]);
    assert_eq!(
        after["fenced_staged_prefix"],
        before["fenced_staged_prefix"]
    );
    assert_eq!(node.lock().store.records(), records);
    node.lock().run_next(&context, &mut Unknown).unwrap_err();
}

#[test]
fn prepare_preserves_attempted_prefix_and_history_while_purging_the_rest() {
    struct Unknown;
    impl Engine for Unknown {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("unknown outcome".into())
        }
    }
    let (a, b) = (id("coglet", 10), id("coglet", 11));
    let old = Node::owner(&a, &["speech.start"]);
    let session = old.connect(5, false);
    old.admit(&session, &start(1)).unwrap();
    old.admit(&session, &start(2)).unwrap();
    let mut context = old.setup["inputs"].clone();
    context["budgets"] = old.setup["manifest"]["budgets"].clone();
    context["budgets"]["max_events"] = json!(1);
    old.lock().run_next(&context, &mut Unknown).unwrap_err();
    let (attempt, records, history) = {
        let guard = old.lock();
        (
            guard.state.runtime.unresolved_attempt.clone().unwrap(),
            guard.store.records().to_vec(),
            serde_json::to_value(&guard.state.runtime).unwrap(),
        )
    };
    assert_eq!(attempt["events"].as_array().unwrap().len(), 1);
    assert_eq!(old.lock().queued(), 2);
    // Admission is deferred during the unresolved attempt (existing rule).
    old.admit(&session, &start(3)).unwrap_err();
    let saga = Saga::new(&a, &b, (1, 2), &["speech.start"], "b2");
    saga.prepare(&old, Role::Old);
    let guard = old.lock();
    assert_eq!(guard.queued(), 1, "only the attempted batch survives");
    assert_eq!(
        guard.state.router.batch(1).unwrap(),
        attempt["events"].as_array().unwrap().clone()
    );
    assert!(guard.state.private_events.is_empty());
    assert_eq!(guard.state.runtime.unresolved_attempt, Some(attempt));
    assert_eq!(guard.store.records(), records);
    assert_eq!(serde_json::to_value(&guard.state.runtime).unwrap(), history);
}

#[test]
fn restart_retains_owner_and_fence_and_never_redelivers_classified_leases() {
    let (a, b) = (id("coglet", 10), id("coglet", 11));
    let mut node = Node::owner(&a, &["speech.start"]);
    let session = node.connect(5, false);
    node.admit(&session, &start(1)).unwrap();
    let records = node.lock().store.records().to_vec();
    drop(session);
    node.reopen();
    {
        let guard = node.lock();
        // Restart has no live lease: classified queue is purged, source
        // highwater and the Owner binding are retained, journals unchanged.
        assert!(guard.state.private_events.is_empty());
        assert_eq!(guard.queued(), 0);
        assert!(guard.state.surface_sequences.contains_key(&src()));
        assert_eq!(guard.store.records(), records);
    }
    let fresh = node.connect(node.next_epoch(), false);
    node.admit(&fresh, &start(2)).unwrap();
    assert_eq!(
        lease_provenance(&node.lock()),
        vec![expect_provenance(&a, 1, "speech.start")]
    );
    // Fence, restart: still fenced, never a fallback to startup pins.
    let saga = Saga::new(&a, &b, (1, 2), &["speech.start"], "c3");
    saga.prepare(&node, Role::Old);
    drop(fresh);
    node.reopen();
    let fresh = node.connect(node.next_epoch() + 50, false);
    denied(node.admit(&fresh, &start(3)));
    assert!(node.lock().state.private_events.is_empty());
}

#[test]
fn recovered_provenance_must_match_source_owner_kind_and_binding() {
    let a = id("coglet", 10);
    let node = Node::owner(&a, &["speech.start"]);
    let session = node.connect(5, false);
    node.admit(&session, &start(1)).unwrap();
    let state = node.snapshot();
    let check = |state: Value| {
        let state: ServiceState = serde_json::from_value(state).unwrap();
        RuntimeService::validate_private_events(&state)
    };
    check(state.clone()).unwrap();
    let ordinal = state["private_events"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    for (field, bad) in [
        ("owner", json!(id("coglet", 99))),
        ("source", json!(id("surface", 98))),
        ("kind", json!("speech.position")),
        ("ownership_epoch", json!(0)),
        // Newer than any binding this WAL ever held: forged.
        ("ownership_epoch", json!(9)),
    ] {
        let mut forged = state.clone();
        forged["private_events"][&ordinal]["provenance"][field] = bad;
        check(forged).unwrap_err();
    }
    // Missing binding with a claimed provenance is also refused.
    let mut forged = state;
    forged["private_bindings"] = json!({});
    check(forged).unwrap_err();
}

include!("../private_read_component_tests.rs");
#[cfg(test)]
include!("../private_ingress_tests.rs");
#[cfg(test)]
include!("../private_retained_grant_tests.rs");
