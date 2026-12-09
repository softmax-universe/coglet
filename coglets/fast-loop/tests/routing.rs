//! Offline public-wake tests. Effects stage in a transactional in-memory host;
//! no network, LLM, OS body, ambient clock or non-deterministic test data.
use coglet_fast_loop_reference::routing::{Failure, Mode, STATE_PATH, State, capability_gap};
use coglet_fast_loop_reference::{BODY, SLOW, USER, WORLD, live_driver, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_types::{Action, Value as Cbor};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn profile(v: Value) -> Cbor {
    coglet_fast_loop::json_to_cbor(&v).unwrap()
}
fn event(source: &str, seq: u64, kind: &str, p: Value) -> Event {
    let Cbor::Map(p) = profile(p) else { panic!() };
    Event {
        source: source.into(),
        seq,
        kind: kind.into(),
        logical_time: seq,
        payload: p
            .into_iter()
            .map(|(k, v)| (k.as_text().unwrap().into(), v))
            .collect(),
        correlation_id: format!("{seq:032x}"),
    }
}
#[derive(Clone, Default)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    refuse: bool,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(
            op,
            Operation::Emit,
            "live routing must never call an LLM or timer"
        );
        if self.refuse {
            return 2;
        }
        self.actions
            .push(coglet_types::decode_typed("common::action", bytes).unwrap());
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|bytes| {
            bytes
                .iter()
                .skip(offset as usize)
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, p: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), bytes.into());
        Ok(())
    }
}
#[derive(Default)]
struct Rig {
    host: Memory,
    step: u64,
    seq: BTreeMap<String, u64>,
}
impl Rig {
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Vec<Action> {
        let seq = self.seq.entry(source.into()).or_default();
        *seq += 1;
        let e = event(source, *seq, kind, p);
        self.batch(&[e]).unwrap()
    }
    fn batch(&mut self, events: &[Event]) -> Result<Vec<Action>, HostError> {
        self.step += 1;
        let mut overlay = self.host.clone();
        overlay.actions.clear();
        // Exercise the actual exported entry, not just the state machine helper.
        wake(
            &mut Context::new(&mut overlay, self.step, self.step, 42),
            events,
        )?;
        let out = overlay.actions.clone();
        self.host = overlay;
        Ok(out)
    }
    fn surprise(&mut self, reason: impl serde::Serialize, key: &str) -> Vec<Action> {
        self.send(WORLD, "world.surprise", json!({"reason":reason,"key":key}))
    }
    fn resume(&mut self, lease: u64) -> Vec<Action> {
        self.send(
            SLOW,
            "slow.resume",
            json!({"lease":lease,"mission":"build","verified_step":1}),
        )
    }
    fn state(&self) -> State {
        serde_json::from_slice(&self.host.files[STATE_PATH]).unwrap()
    }
    fn start(&mut self) -> u64 {
        self.send(SLOW, "slow.start", json!({"mission":"build"}));
        self.state().lease
    }
    fn submit(&mut self, lease: u64, step: u64, skill: &str) -> Vec<Action> {
        self.send(
            SLOW,
            "slow.step",
            json!({"lease":lease,"mission":"build","step":step,"skill":skill}),
        )
    }
    fn work(&mut self, lease: u64, step: u64) -> Action {
        let a = self.submit(lease, step, "advance");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].capability, "body.advance");
        a[0].clone()
    }
    fn outcome(&mut self, a: &Action, ok: bool) -> Vec<Action> {
        let seq = self.seq.entry(BODY.into()).or_default();
        *seq += 1;
        let p = if ok {
            json!({"id":a.id,"correlation_id":a.correlation_id,"status":"succeeded","result":{"state":{"position":*seq,"stop":true,"hazard":true,"come here":true,"wait":true}}})
        } else {
            json!({"id":a.id,"correlation_id":a.correlation_id,"status":"failed","error":{"code":"conflict","message":"occupied","retryable":true}})
        };
        self.receipt(a, BODY, "action.outcome", p)
    }
    fn receipt(&mut self, a: &Action, source: &str, kind: &str, p: Value) -> Vec<Action> {
        let e = self.queue_receipt(a, source, kind, p);
        self.batch(&[e]).unwrap()
    }
    fn queue_receipt(&mut self, a: &Action, source: &str, kind: &str, p: Value) -> Event {
        let seq = *self.seq.entry(source.into()).or_default();
        let bytes = self
            .host
            .files
            .entry("/data/inbox.jsonl".into())
            .or_default();
        let index = bytes.iter().filter(|b| **b == b'\n').count() as u64;
        let id = format!("{:032x}", index + 100);
        let row = json!({"index":index,"id":id,"sender":source,"event":{"source":source,"seq":seq,"kind":kind,"logical_time":self.step,"correlation_id":a.correlation_id,"payload":p}});
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        let mut e = event(
            coglet_fast_loop_reference::COGLET,
            index + 1,
            "runtime.inbox",
            json!({"index":index,"id":id}),
        );
        e.correlation_id = a.correlation_id.clone();
        e
    }
    fn ack(&mut self, pause: &Action) -> Action {
        *self.seq.entry(BODY.into()).or_default() += 1;
        let actions = self.receipt(pause, BODY, "action.outcome", json!({"id":pause.id,"correlation_id":pause.correlation_id,"status":"succeeded","result":{"paused":true,"lease":self.state().lease}}));
        assert_eq!(actions.len(), 1);
        actions[0].clone()
    }
}
fn arg<'a>(a: &'a Action, key: &str) -> &'a str {
    a.args[key].as_text().unwrap()
}

#[test]
fn installed_reflexes_and_skills_route_without_llm_from_public_entry() {
    for (trigger, cap, world) in [
        ("stop", "body.stop", false),
        ("come here", "body.come", false),
        ("advance", "body.advance", false),
        ("hazard", "body.avoid", true),
    ] {
        let (source, kind, p) = if world {
            (WORLD, "world.observation", json!({"reflex":trigger}))
        } else {
            (USER, "user.request", json!({"intent":trigger}))
        };
        let mut r = Rig::default();
        let a = r.send(source, kind, p);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].capability, cap);
        assert_eq!(a[0].correlation_id, format!("{:032x}", 1));
        r.outcome(&a[0], true);
        assert_eq!(r.state().mode, Mode::Idle);
    }
}
#[test]
fn novel_intents_and_observations_go_to_slow_not_factory() {
    let mut r = Rig::default();
    for (src, kind, p) in [
        (USER, "user.request", json!({"intent":"build castle"})),
        (WORLD, "world.observation", json!({"occupied":true})),
    ] {
        let a = r.send(src, kind, p);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].capability, "slow.route");
        assert!(a[0].args.contains_key("event"));
    }
}
#[test]
fn preempt_waits_for_body_fence_and_never_replays_uncertain_step() {
    let mut r = Rig::default();
    let lease = r.start();
    let work = r.work(lease, 1);
    assert_eq!(r.state().cursor.unwrap().verified_step, 0);
    let a = r.send(USER, "user.request", json!({"intent":"stop"}));
    assert_eq!(
        a.iter().map(|a| a.capability.as_str()).collect::<Vec<_>>(),
        ["slow.control", "body.pause"]
    );
    assert_eq!(arg(&a[0], "kind"), "pause");
    assert_eq!(r.state().mode, Mode::Pausing);
    assert!(
        r.submit(lease, 2, "advance")
            .iter()
            .all(|a| a.capability != "body.advance")
    );
    assert!(
        r.send(
            BODY,
            "body.paused",
            json!({"lease":lease,"pause_id":a[1].id})
        )
        .is_empty()
    );
    let stop = r.ack(&a[1]);
    assert_eq!(stop.capability, "body.stop");
    assert!(
        r.outcome(&work, true).is_empty(),
        "late old receipt cannot advance cursor"
    );
    let done = r.outcome(&stop, true);
    assert_eq!(arg(&done[0], "kind"), "preempted");
    assert_eq!(r.state().mode, Mode::Idle);
    assert!(r.state().cursor.is_none());
}
#[test]
fn verified_cursor_resumes_only_after_safe_reflex_and_fresh_lease() {
    let mut r = Rig::default();
    let lease = r.start();
    let work = r.work(lease, 1);
    r.outcome(&work, true);
    assert_eq!(r.state().cursor.unwrap().verified_step, 1);
    let a = r.send(USER, "user.request", json!({"intent":"wait"}));
    let wait = r.ack(&a[1]);
    let done = r.outcome(&wait, true);
    assert_eq!(arg(&done[0], "kind"), "resume_available");
    assert_eq!(r.state().mode, Mode::Paused);
    let paused_lease = r.state().lease;
    let stale = r.resume(lease);
    assert_eq!(stale[0].capability, "slow.route");
    assert_eq!(r.state().mode, Mode::Paused);
    r.resume(paused_lease);
    let resumed = r.state().lease;
    assert!(resumed > paused_lease);
    assert_eq!(r.state().mode, Mode::Slow);
    assert_eq!(r.submit(resumed, 1, "advance")[0].capability, "slow.route");
    let next = r.work(resumed, 2);
    r.outcome(&next, true);
    assert_eq!(r.state().cursor.unwrap().verified_step, 2);
}
#[test]
fn tactical_failures_never_become_factory_tickets_even_when_repeated() {
    for reason in [
        Failure::OutOfReach,
        Failure::Occupied,
        Failure::MissingMaterials,
        Failure::Other,
    ] {
        assert!(!capability_gap(reason, u64::MAX));
        let mut r = Rig::default();
        for _ in 0..5 {
            let a = r.surprise(reason, "place");
            assert_eq!(a[0].capability, "slow.route");
        }
    }
    let mut r = Rig::default();
    let lease = r.start();
    let work = r.work(lease, 1);
    let a = r.outcome(&work, false);
    assert_eq!(a[0].capability, "slow.route");
    assert_eq!(arg(&a[1], "kind"), "preempted");
    assert_eq!(r.state().mode, Mode::Idle);
    r.start();
}
#[test]
fn only_missing_capabilities_or_repeated_same_policy_surprise_emit_feature() {
    for reason in ["missing_op", "missing_skill"] {
        let mut r = Rig::default();
        assert_eq!(r.surprise(reason, "place")[0].capability, "feature.request");
        assert_eq!(r.surprise(reason, "place")[0].capability, "slow.route");
    }
    let mut r = Rig::default();
    for key in ["a", "b", "a", "b", "a"] {
        let a = r.surprise("policy_surprise", key);
        assert_eq!(
            a[0].capability,
            if key == "a" && r.seq[WORLD] == 5 {
                "feature.request"
            } else {
                "slow.route"
            }
        );
    }
    let lease = r.start();
    let a = r.submit(lease, 1, "not_installed");
    assert_eq!(a[0].capability, "feature.request");
    assert_eq!(a[1].capability, "slow.route");
}
#[test]
fn foreign_duplicate_and_stale_events_cannot_act_or_advance() {
    let mut r = Rig::default();
    assert!(
        r.send(SLOW, "user.request", json!({"intent":"stop"}))
            .is_empty()
    );
    let e = event(USER, 5, "user.request", json!({"intent":"stop"}));
    let a = r.batch(std::slice::from_ref(&e)).unwrap();
    assert!(r.batch(&[e]).unwrap().is_empty());
    assert!(
        r.batch(&[event(USER, 4, "user.request", json!({"intent":"stop"}))])
            .unwrap()
            .is_empty()
    );
    let mut wrong = event(
        BODY,
        1,
        "action.outcome",
        json!({"id":a[0].id,"status":"succeeded"}),
    );
    wrong.correlation_id = "000000000000000000000000000000ff".into();
    assert!(r.batch(&[wrong]).unwrap().is_empty());
    assert_eq!(r.state().mode, Mode::Reflex);
}
#[test]
fn checkpoints_replay_and_host_refusal_roll_back_custody() {
    fn trace() -> Memory {
        let mut r = Rig::default();
        r.start();
        let a = r.send(USER, "user.request", json!({"intent":"stop"}));
        let stop = r.ack(&a[1]);
        r.outcome(&stop, true);
        r.host
    }
    let a = trace();
    let b = trace();
    assert_eq!(a.files, b.files);
    assert_eq!(
        serde_json::to_vec(&a.actions).unwrap(),
        serde_json::to_vec(&b.actions).unwrap()
    );
    let mut r = Rig::default();
    r.start();
    let before = r.host.files.clone();
    r.host.refuse = true;
    assert_eq!(
        r.batch(&[event(USER, 1, "user.request", json!({"intent":"stop"}))])
            .unwrap_err(),
        HostError::PermissionDenied
    );
    assert_eq!(r.host.files, before);
    assert_eq!(r.state().mode, Mode::Slow);
    // Load is also the normal reopen path: no process-local controller state.
    let s = live_driver()
        .load(&mut Context::new(&mut r.host, 99, 99, 42))
        .unwrap();
    assert_eq!(s.mode, Mode::Slow);
}

#[test]
fn mission_release_requires_resolved_body_and_matching_owner() {
    let mut r = Rig::default();
    let lease = r.start();
    let work = r.work(lease, 1);
    let p = json!({"lease":lease,"mission":"build"});
    assert_eq!(
        r.send(SLOW, "slow.release", p.clone())[0].capability,
        "slow.route"
    );
    assert_eq!(r.state().mode, Mode::Slow);
    r.outcome(&work, true);
    assert_eq!(
        r.send(
            SLOW,
            "slow.release",
            json!({"lease":lease,"mission":"other"})
        )[0]
        .capability,
        "slow.route"
    );
    let a = r.send(SLOW, "slow.release", p);
    assert_eq!(arg(&a[0], "kind"), "released");
    assert!(r.start() > lease);
}
#[test]
fn surprise_hazard_preempts_and_retains_replacement_correlation() {
    let mut r = Rig::default();
    r.start();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert!(
        r.send(
            WORLD,
            "world.surprise",
            json!({"reflex":"hazard","reason":"other"})
        )
        .is_empty()
    );
    assert!(
        r.send(USER, "user.request", json!({"intent":"stop"}))
            .is_empty()
    );
    let stop = r.ack(&a[1]);
    assert_eq!(stop.capability, "body.stop");
    assert_eq!(stop.correlation_id, format!("{:032x}", 2));
    assert_ne!(stop.correlation_id, a[1].correlation_id);
    let mut idle = Rig::default();
    assert_eq!(
        idle.send(
            WORLD,
            "world.surprise",
            json!({"reflex":"hazard","reason":"other"})
        )[0]
        .capability,
        "body.avoid"
    );
}
#[test]
fn runtime_rejections_release_failed_actions_but_never_fake_a_pause_fence() {
    let mut r = Rig::default();
    let lease = r.start();
    let work = r.work(lease, 1);
    let a = r.receipt(&work,coglet_fast_loop_reference::COGLET,"runtime.action_rejected",json!({"id":work.id,"correlation_id":work.correlation_id,"accepted":false,"error":{"code":"permission_denied","message":"denied","retryable":false}}));
    assert_eq!(a[0].capability, "slow.route");
    assert_eq!(r.state().mode, Mode::Idle);
    r.start();
    let pause = r.send(USER, "user.request", json!({"intent":"stop"}));
    let out = r.outcome(&pause[1], false);
    assert_eq!(arg(&out[1], "kind"), "preempted");
    assert_eq!(r.state().mode, Mode::Pausing);
    assert!(out.iter().all(|a| a.capability != "body.stop"));
    assert!(
        r.send(BODY, "body.paused", json!({"lease":r.state().lease}))
            .is_empty()
    );
    assert_eq!(r.state().mode, Mode::Pausing);
    let retry = r.send(USER, "user.request", json!({"intent":"stop"}));
    assert_eq!(retry[1].capability, "body.pause");
    assert_ne!(retry[1].id, pause[1].id);
    assert!(
        r.send(
            BODY,
            "body.paused",
            json!({"lease":r.state().lease-1,"pause_id":pause[1].id})
        )
        .is_empty()
    );
    let stop = r.ack(&retry[1]);
    assert_eq!(stop.capability, "body.stop");
    r.outcome(&stop, true);
    assert_eq!(r.state().mode, Mode::Idle);
}
#[test]
fn corrupt_announced_inbox_range_cannot_partially_apply_or_dispatch() {
    let mut r = Rig::default();
    let a = r.send(USER, "user.request", json!({"intent":"stop"}));
    r.outcome(&a[0], true);
    let before = r.host.files[STATE_PATH].clone();
    r.host
        .files
        .get_mut("/data/inbox.jsonl")
        .unwrap()
        .extend(b"{}\n");
    let mut e = event(
        coglet_fast_loop_reference::COGLET,
        2,
        "runtime.inbox",
        json!({"index":1,"id":format!("{:032x}",101)}),
    );
    e.correlation_id = format!("{:032x}", 1);
    assert!(
        r.batch(&[
            e,
            event(USER, 2, "user.request", json!({"intent":"advance"}))
        ])
        .is_err()
    );
    assert_eq!(r.host.files[STATE_PATH], before);
}

#[test]
fn consumed_inbox_prefix_over_one_mib_does_not_strand_a_new_terminal() {
    let mut r = Rig::default();
    let a = r.send(USER, "user.request", json!({"intent":"stop"}));
    for _ in 0..9 {
        r.receipt(
            &a[0],
            WORLD,
            "history.record",
            json!({"padding":"x".repeat(128*1024)}),
        );
    }
    assert!(r.host.files["/data/inbox.jsonl"].len() > 1024 * 1024);
    r.outcome(&a[0], true);
    assert_eq!(r.state().mode, Mode::Idle);
}

#[test]
fn oversized_unread_batch_and_mixed_legacy_wakes_make_progress() {
    for mixed in [false, true] {
        let mut r = Rig::default();
        let a = r.send(USER, "user.request", json!({"intent":"stop"}))[0].clone();
        if mixed {
            r.receipt(
                &a,
                coglet_fast_loop_reference::AUTHORITY,
                "policy.install",
                json!({"version":1,"policy":{"delta":1},"slow_required":[],"set_aside":[]}),
            );
        }
        for _ in 0..9 {
            r.queue_receipt(
                &a,
                WORLD,
                "history.record",
                json!({"padding":"x".repeat(128*1024)}),
            );
        }
        assert!(r.host.files["/data/inbox.jsonl"].len() > 1024 * 1024);
        *r.seq.entry(BODY.into()).or_default() += 1;
        let terminal = r.queue_receipt(
            &a,
            BODY,
            "action.outcome",
            json!({"id":a.id,
            "correlation_id":a.correlation_id,"status":"succeeded","result":{"state":{"stop":true}}}),
        );
        let mut events = vec![terminal];
        if mixed {
            events.push(event(WORLD, 20, "counter.state", json!({"count":0})));
        }
        r.batch(&events).unwrap();
        assert_eq!(r.state().mode, Mode::Idle);
        // Both readers must resume from their own persisted offsets after reopen,
        // not read the >1MiB consumed prefix on a subsequent mixed wake.
        let a = r.send(USER, "user.request", json!({"intent":"stop"}))[0].clone();
        *r.seq.entry(BODY.into()).or_default() += 1;
        let e = r.queue_receipt(
            &a,
            BODY,
            "action.outcome",
            json!({"id":a.id,
            "correlation_id":a.correlation_id,"status":"succeeded","result":{"state":{"stop":true}}}),
        );
        r.batch(
            &[e, event(WORLD, 21, "counter.state", json!({"count":1}))]
                .into_iter()
                .filter(|e| mixed || e.kind != "counter.state")
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(r.state().mode, Mode::Idle);
    }
}

#[test]
fn live_deltas_verify_receipts_and_fence_unchanged_state_repetition() {
    for result in [json!({}), json!({"state":{"position":0}})] {
        let mut r = Rig::default();
        r.send(WORLD, "world.observation", json!({"state":{"position":0}}));
        let lease = r.start();
        let a = r.work(lease, 1);
        assert!(a.args.contains_key("expected_delta"));
        *r.seq.entry(BODY.into()).or_default() += 1;
        let out = r.receipt(
            &a,
            BODY,
            "action.outcome",
            json!({"id":a.id,
            "correlation_id":a.correlation_id,"status":"succeeded","result":result}),
        );
        assert!(
            out.iter()
                .all(|a| a.args.get("kind").and_then(Cbor::as_text) != Some("verified"))
        );
        assert_eq!(r.state().mode, Mode::Idle);
        r.start();
        assert_eq!(
            r.submit(r.state().lease, 1, "advance")[0].capability,
            "slow.route"
        );
        // A genuinely changed authoritative local world permits tactical replanning.
        r.send(WORLD, "world.observation", json!({"state":{"position":99}}));
        let a = r.work(r.state().lease, 1);
        r.outcome(&a, true);
        assert_eq!(r.state().cursor.unwrap().verified_step, 1);
    }
    let mut r = Rig::default();
    let a = r.send(USER, "user.request", json!({"intent":"advance"}))[0].clone();
    r.surprise("policy_surprise", "advance");
    r.outcome(&a, false);
    assert_eq!(
        r.send(USER, "user.request", json!({"intent":"advance"}))[0].capability,
        "slow.route"
    );
}

#[test]
fn bounded_router_fails_closed_on_oversized_batch() {
    let mut r = Rig::default();
    let events = vec![event(USER, 1, "user.request", json!({"intent":"stop"})); 65];
    assert_eq!(r.batch(&events).unwrap_err(), HostError::ResourceExhausted);
    assert!(r.host.files.is_empty());
}
