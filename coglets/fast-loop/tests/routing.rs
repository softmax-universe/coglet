//! Offline public-wake tests. Effects stage in a transactional in-memory host;
//! no network, LLM, OS body, ambient clock or non-deterministic test data.
use coglet_fast_loop_reference::routing::{Failure, Mode, STATE_PATH, State, capability_gap};
use coglet_fast_loop_reference::{AUTHORITY, BODY, COGLET, SLOW, USER, WORLD, live_driver, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_types::{Action, Value as Cbor};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[test]
fn router_kind_refuses_numeric_variants_and_preserves_immediate_surprise_ban() {
    use coglet_fast_loop::policy::ExpectedResult;
    use coglet_fast_loop_reference::routing::{Config, Router, Skill};
    let mut rig = Rig::default();
    rig.send(
        WORLD,
        "world.observation",
        json!({"state":{"situation":"stuck"}}),
    );
    for delta in 0..4 {
        let router = Router(Config {
            coglet: COGLET.into(),
            user: USER.into(),
            llm_sender: AUTHORITY.into(),
            world: WORLD.into(),
            slow: SLOW.into(),
            body: BODY.into(),
            action_deadline_us: 100,
            fast_hedge_ms: 1500,
            skills: vec![Skill {
                trigger: "try".into(),
                capability: "body.advance".into(),
                args: BTreeMap::from([("delta".into(), Cbor::Integer(delta.into()))]),
                priority: 0,
                preserves_cursor: true,
                expected: ExpectedResult::Changed {
                    pointer: "/position".into(),
                },
            }],
        });
        let e = event(
            USER,
            delta as u64 + 100,
            "user.request",
            json!({"intent":"try"}),
        );
        rig.actions.clear();
        router
            .wake(&mut Context::new(&mut rig, 1, 1, 42), &[e])
            .unwrap();
        let body = rig
            .actions
            .iter()
            .find(|a| a.capability == "body.advance")
            .cloned();
        assert_eq!(body.is_some(), delta < 3);
        if let Some(a) = body {
            let receipt = rig.queue_receipt(&a, BODY, "action.outcome", json!({"status":"failed","error":{"code":"conflict","message":"occupied","retryable":true}}));
            router
                .wake(&mut Context::new(&mut rig, 2, 2, 42), &[receipt])
                .unwrap();
            assert_eq!(
                rig.field("forbidden").as_array().unwrap().len(),
                delta as usize + 1
            );
        }
    }
}
type Read = Result<Option<Vec<u8>>, HostError>;
const INBOX: &str = "/data/inbox.jsonl";
fn event(source: &str, seq: u64, kind: &str, p: Value) -> Event {
    let Cbor::Map(p) = coglet_fast_loop::json_to_cbor(&p).unwrap() else {
        panic!()
    };
    let payload = p
        .into_iter()
        .map(|(k, v)| (k.as_text().unwrap().into(), v))
        .collect();
    Event {
        source: source.into(),
        seq,
        kind: kind.into(),
        logical_time: seq,
        payload,
        correlation_id: format!("{seq:032x}"),
    }
}
#[derive(Clone, Default)]
struct Rig {
    step: u64,
    seq: BTreeMap<String, u64>,
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    refuse: bool,
}
impl Host for Rig {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(op, Operation::Emit, "no LLM/timer calls");
        if self.refuse {
            return 2;
        }
        self.actions
            .push(coglet_types::decode_typed("common::action", bytes).unwrap());
        0
    }
    fn read_file(&mut self, p: &str) -> Read {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(&mut self, p: &str, offset: u64, limit: usize) -> Read {
        Ok(self.files.get(p).map(|b| {
            let start = (offset as usize).min(b.len());
            b[start..start.saturating_add(limit).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), bytes.into());
        Ok(())
    }
}
// Repeated fixture forwarding is data, not a second routing implementation.
macro_rules! inputs {
    ($( $name:ident($($arg:ident: $ty:ty),*) => $source:ident, $kind:literal, $payload:expr; )*) => {
        $(fn $name(&mut self, $($arg: $ty),*) -> Vec<Action> {
            self.send($source, $kind, $payload)
        })*
    };
}
impl Rig {
    inputs! {
        user(intent: &str) => USER, "user.request", json!({"intent":intent});
        paused(lease: u64, id: Option<&str>) => BODY, "body.paused", json!({"lease":lease,"pause_id":id});
        surprise(reason: impl serde::Serialize, key: &str) => WORLD, "world.surprise", json!({"reason":reason,"key":key});
        resume(lease: u64) => SLOW, "slow.resume", json!({"lease":lease,"mission":"build","verified_step":1});
        submit(lease: u64, step: u64, skill: &str) => SLOW, "slow.step", json!({"lease":lease,"mission":"build","step":step,"skill":skill});
        release(lease: u64, mission: &str) => SLOW, "slow.release", json!({"lease":lease,"mission":mission});
        hazard() => WORLD, "world.surprise", json!({"reflex":"hazard","reason":"other"});
        observe(position: u64) => WORLD, "world.observation", json!({"state":{"position":position}});
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Vec<Action> {
        let seq = self.seq.entry(source.into()).or_default();
        *seq += 1;
        let e = event(source, *seq, kind, p);
        self.batch(&[e]).unwrap()
    }
    fn batch(&mut self, events: &[Event]) -> Result<Vec<Action>, HostError> {
        self.step += 1;
        let mut overlay = self.clone();
        overlay.actions.clear();
        // Exercise the actual exported entry, not just the state machine helper.
        wake(
            &mut Context::new(&mut overlay, self.step, self.step, 42),
            events,
        )?;
        let out = overlay.actions.clone();
        *self = overlay;
        Ok(out)
    }
    fn state(&self) -> State {
        serde_json::from_slice(&self.files[STATE_PATH]).unwrap()
    }
    fn idle(&self) {
        let s = self.state();
        assert_eq!((s.mode, s.cursor), (Mode::Idle, None));
    }
    fn start(&mut self) -> u64 {
        self.send(SLOW, "slow.start", json!({"mission":"build"}));
        self.state().lease
    }
    fn moving(&mut self) -> (u64, Action) {
        let lease = self.start();
        (lease, self.work(lease, 1))
    }
    fn padding(&mut self, a: &Action, consumed: bool) {
        for _ in 0..9 {
            let e = self.queue_receipt(
                a,
                WORLD,
                "history.record",
                json!({"padding":"x".repeat(128*1024)}),
            );
            if consumed {
                self.batch(&[e]).unwrap();
            }
        }
        assert!(self.files[INBOX].len() > 1024 * 1024);
    }
    fn work(&mut self, lease: u64, step: u64) -> Action {
        let a = self.submit(lease, step, "advance");
        assert_eq!(a.len(), 1);
        cap(&a, "body.advance");
        a[0].clone()
    }
    fn terminal(&mut self, a: &Action, result: Value) -> Vec<Action> {
        self.receipt(a, BODY, "action.outcome", result)
    }
    fn field(&self, key: &str) -> Value {
        serde_json::to_value(self.state()).unwrap()[key].clone()
    }
    fn outcome(&mut self, a: &Action, ok: bool) -> Vec<Action> {
        let position = self.seq.get(BODY).copied().unwrap_or(0) + 1;
        let p = if ok {
            json!({"state":{"position":position,"stop":true,"hazard":true,"come here":true,"wait":true}})
        } else {
            json!({"status":"failed","error":{"code":"conflict","message":"occupied","retryable":true}})
        };
        self.terminal(a, p)
    }
    fn receipt(&mut self, a: &Action, source: &str, kind: &str, p: Value) -> Vec<Action> {
        let e = self.queue_receipt(a, source, kind, p);
        self.batch(&[e]).unwrap()
    }
    fn queue_receipt(&mut self, a: &Action, source: &str, kind: &str, mut p: Value) -> Event {
        let seq = self.seq.entry(source.into()).or_default();
        if kind == "action.outcome" {
            *seq += 1;
            if p.get("status").is_none() {
                p = json!({"status":"succeeded","result":p});
            }
            p["id"] = json!(a.id);
            p["correlation_id"] = json!(a.correlation_id);
        }
        let seq = *seq;
        let bytes = self.files.entry(INBOX.into()).or_default();
        let index = bytes.iter().filter(|b| **b == b'\n').count() as u64;
        let id = format!("{:032x}", index + 100);
        let row = json!({"index":index,"id":id,"sender":source,"event":{"source":source,"seq":seq,"kind":kind,"logical_time":self.step,"correlation_id":a.correlation_id,"payload":p}});
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        let mut e = event(
            COGLET,
            index + 1,
            "runtime.inbox",
            json!({"index":index,"id":id}),
        );
        e.correlation_id = a.correlation_id.clone();
        e
    }
    fn ack(&mut self, pause: &Action) -> Action {
        let p = json!({"paused":true,"lease":self.state().lease});
        let actions = self.terminal(pause, p);
        assert_eq!(actions.len(), 1);
        actions[0].clone()
    }
}
fn caps(actions: &[Action], expected: &[&str]) {
    let caps: Vec<_> = actions.iter().map(|a| a.capability.as_str()).collect();
    assert_eq!(caps, expected);
}
fn no_cap(actions: &[Action], cap: &str) {
    assert!(actions.iter().all(|a| a.capability != cap));
}
fn cap(actions: &[Action], expected: &str) {
    assert_eq!(actions[0].capability, expected);
}
fn empty(actions: Vec<Action>) {
    assert!(actions.is_empty());
}
fn arg<'a>(a: &'a Action, key: &str) -> &'a str {
    a.args[key].as_text().unwrap()
}
macro_rules! routes {
    ($($source:ident, $kind:literal, $payload:tt => $cap:literal;)*) => {
        [$(($source, $kind, json!($payload), $cap)),*]
    };
}
#[test]
fn installed_public_inputs_route_without_llm_or_factory() {
    for (src, kind, p, expected) in routes! {
        USER, "user.request", {"intent":"stop"} => "body.stop";
        USER, "user.request", {"intent":"come here"} => "body.come";
        USER, "user.request", {"intent":"advance"} => "body.advance";
        WORLD, "world.observation", {"reflex":"hazard"} => "body.avoid";
        WORLD, "world.observation", {"occupied":true} => "slow.route";
    } {
        let mut r = Rig::default();
        let a = r.send(src, kind, p);
        caps(&a, &[expected]);
        assert_eq!(a[0].correlation_id, format!("{:032x}", 1));
        if expected == "slow.route" {
            assert!(a[0].args.contains_key("event"));
        } else {
            r.outcome(&a[0], true);
            r.idle();
        }
    }
}
#[test]
fn preemption_fences_uncertain_work_and_only_resumes_verified_preserved_cursors() {
    for (intent, verified) in [("stop", false), ("wait", true)] {
        let mut r = Rig::default();
        let (lease, work) = r.moving();
        if verified {
            r.outcome(&work, true);
        }
        assert_eq!(r.state().cursor.unwrap().verified_step, u64::from(verified));
        let a = r.user(intent);
        caps(&a, &["slow.control", "body.pause"]);
        assert_eq!(arg(&a[0], "kind"), "pause");
        assert_eq!(r.state().mode, Mode::Pausing);
        no_cap(&r.submit(lease, 2, "advance"), "body.advance");
        empty(r.paused(lease, Some(&a[1].id)));
        let reflex = r.ack(&a[1]);
        assert_eq!(reflex.capability, format!("body.{intent}"));
        empty(r.outcome(&work, true)); // Late old receipt cannot advance cursor.
        let done = r.outcome(&reflex, true);
        let expected = if verified {
            "resume_available"
        } else {
            "preempted"
        };
        assert_eq!(arg(&done[0], "kind"), expected);
        if !verified {
            r.idle();
            continue;
        }
        assert_eq!(r.state().mode, Mode::Paused);
        let paused_lease = r.state().lease;
        cap(&r.resume(lease), "slow.route");
        assert_eq!(r.state().mode, Mode::Paused);
        r.resume(paused_lease);
        let resumed = r.state().lease;
        assert!(resumed > paused_lease);
        assert_eq!(r.state().mode, Mode::Slow);
        cap(&r.submit(resumed, 1, "advance"), "slow.route");
        let next = r.work(resumed, 2);
        r.outcome(&next, true);
        assert_eq!(r.state().cursor.unwrap().verified_step, 2);
    }
}
#[test]
fn tactical_and_capability_failures_have_distinct_repeated_routing() {
    use Failure::*;
    for (reason, missing) in [
        (OutOfReach, false),
        (Occupied, false),
        (MissingMaterials, false),
        (Other, false),
        (MissingOp, true),
        (MissingSkill, true),
    ] {
        assert_eq!(capability_gap(reason, u64::MAX), missing);
        let mut r = Rig::default();
        for n in 0..5 {
            let expected = if missing && n == 0 {
                "feature.request"
            } else {
                "slow.route"
            };
            cap(&r.surprise(reason, "place"), expected);
        }
    }
    let mut r = Rig::default();
    let (_, work) = r.moving();
    let a = r.outcome(&work, false);
    cap(&a, "slow.route");
    assert_eq!(
        arg(
            a.iter().find(|a| a.capability == "slow.control").unwrap(),
            "kind"
        ),
        "preempted"
    );
    assert_eq!(r.state().mode, Mode::Idle);
    r.start();
}
#[test]
fn repeated_policy_surprises_and_uninstalled_skills_emit_features() {
    let mut r = Rig::default();
    for key in ["a", "b", "a", "b", "a"] {
        let a = r.surprise("policy_surprise", key);
        let expected = if r.seq[WORLD] == 5 {
            "feature.request"
        } else {
            "slow.route"
        };
        cap(&a, expected);
    }
    let lease = r.start();
    let a = r.submit(lease, 1, "not_installed");
    caps(&a, &["feature.request", "slow.control", "slow.route"]);
    assert_eq!(arg(&a[1], "kind"), "not_entered");
}
#[test]
fn foreign_duplicate_and_stale_events_cannot_act_or_advance() {
    let mut r = Rig::default();
    empty(r.send(SLOW, "user.request", json!({"intent":"stop"})));
    let e = event(USER, 5, "user.request", json!({"intent":"stop"}));
    let a = r.batch(std::slice::from_ref(&e)).unwrap();
    empty(r.batch(&[e]).unwrap());
    let stale = event(USER, 4, "user.request", json!({"intent":"stop"}));
    empty(r.batch(&[stale]).unwrap());
    let mut wrong = event(
        BODY,
        1,
        "action.outcome",
        json!({"id":a[0].id,"status":"succeeded"}),
    );
    wrong.correlation_id = "000000000000000000000000000000ff".into();
    empty(r.batch(&[wrong]).unwrap());
    assert_eq!(r.state().mode, Mode::Reflex);
}
#[test]
fn checkpoints_replay_and_host_refusal_roll_back_custody() {
    fn trace() -> Rig {
        let mut r = Rig::default();
        r.start();
        let a = r.user("stop");
        let stop = r.ack(&a[1]);
        r.outcome(&stop, true);
        r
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
    let before = r.files.clone();
    r.refuse = true;
    let e = event(USER, 1, "user.request", json!({"intent":"stop"}));
    assert_eq!(r.batch(&[e]).unwrap_err(), HostError::PermissionDenied);
    assert_eq!(r.files, before);
    assert_eq!(r.state().mode, Mode::Slow);
    // Load is also the normal reopen path: no process-local controller state.
    let s = live_driver()
        .load(&mut Context::new(&mut r, 99, 99, 42))
        .unwrap();
    assert_eq!(s.mode, Mode::Slow);
}
#[test]
fn mission_release_requires_resolved_body_and_matching_owner() {
    let mut r = Rig::default();
    let (lease, work) = r.moving();
    cap(&r.release(lease, "build"), "slow.route");
    assert_eq!(r.state().mode, Mode::Slow);
    r.outcome(&work, true);
    cap(&r.release(lease, "other"), "slow.route");
    let a = r.release(lease, "build");
    assert_eq!(arg(&a[0], "kind"), "released");
    assert!(r.start() > lease);
}
#[test]
fn surprise_hazard_preempts_and_retains_replacement_correlation() {
    let mut r = Rig::default();
    r.start();
    let a = r.user("come here");
    empty(r.hazard());
    empty(r.user("stop"));
    let stop = r.ack(&a[1]);
    assert_eq!(stop.capability, "body.stop");
    assert_eq!(stop.correlation_id, format!("{:032x}", 2));
    assert_ne!(stop.correlation_id, a[1].correlation_id);
    let mut idle = Rig::default();
    cap(&idle.hazard(), "body.avoid");
}
#[test]
fn runtime_rejections_release_failed_actions_but_never_fake_a_pause_fence() {
    for (intent, expected) in [("stop", "body.stop"), ("wait", "body.wait")] {
        let mut r = Rig::default();
        let (_, work) = r.moving();
        let a = r.receipt(&work,COGLET,"runtime.action_rejected",json!({"id":work.id,"correlation_id":work.correlation_id,"accepted":false,"error":{"code":"permission_denied","message":"denied","retryable":false}}));
        cap(&a, "slow.route");
        assert_eq!(r.state().mode, Mode::Idle);
        r.observe(10);
        let lease = r.start();
        let interrupted = r.work(lease, 1);
        let pause = r.user(intent);
        let out = r.outcome(&pause[1], false);
        assert_eq!(arg(&out[1], "kind"), "preempted");
        assert_eq!(r.state().mode, Mode::Pausing);
        assert!(r.state().cursor.is_none());
        empty(r.outcome(&interrupted, true));
        assert!(r.state().cursor.is_none());
        no_cap(&out, "body.stop");
        empty(r.paused(r.state().lease, None));
        assert_eq!(r.state().mode, Mode::Pausing);
        let retry = r.user(intent);
        assert_eq!(retry[0].capability, "body.pause");
        assert_ne!(retry[0].id, pause[1].id);
        empty(r.paused(r.state().lease - 1, Some(&pause[1].id)));
        let stop = r.ack(&retry[0]);
        assert_eq!(stop.capability, expected);
        r.outcome(&stop, true);
        assert_eq!(r.state().mode, Mode::Idle);
        r.start();
    }
}
#[test]
fn corrupt_announced_inbox_range_cannot_partially_apply_or_dispatch() {
    let mut r = Rig::default();
    let a = r.user("stop");
    r.outcome(&a[0], true);
    let before = r.files[STATE_PATH].clone();
    r.files.get_mut(INBOX).unwrap().extend(b"{}\n");
    let mut e = event(
        COGLET,
        2,
        "runtime.inbox",
        json!({"index":1,"id":format!("{:032x}",101)}),
    );
    e.correlation_id = format!("{:032x}", 1);
    let next = event(USER, 2, "user.request", json!({"intent":"advance"}));
    assert!(r.batch(&[e, next]).is_err());
    assert_eq!(r.files[STATE_PATH], before);
}
#[test]
fn oversized_consumed_unread_and_mixed_inboxes_reopen_with_independent_offsets() {
    for (consumed, mixed) in [(true, false), (false, false), (false, true)] {
        let mut r = Rig::default();
        let a = r.user("stop")[0].clone();
        if mixed {
            r.receipt(
                &a,
                AUTHORITY,
                "policy.install",
                json!({"version":1,"policy":{"delta":1},"slow_required":[],"set_aside":[]}),
            );
        }
        r.padding(&a, consumed);
        for count in 0..2 {
            let a = if count == 0 {
                a.clone()
            } else {
                r.user("stop")[0].clone()
            };
            let e = r.queue_receipt(&a, BODY, "action.outcome", json!({"state":{"stop":true}}));
            let mut events = vec![e];
            if mixed {
                events.push(event(
                    WORLD,
                    20 + count,
                    "counter.state",
                    json!({"count":count}),
                ));
            }
            r.batch(&events).unwrap();
            assert_eq!(r.state().mode, Mode::Idle);
        }
    }
}
#[test]
fn live_deltas_verify_receipts_and_fence_unchanged_state_repetition() {
    for result in [json!({}), json!({"state":{"position":0}})] {
        let mut r = Rig::default();
        r.observe(0);
        let (_, a) = r.moving();
        assert!(a.args.contains_key("expected_delta"));
        let out = r.terminal(&a, result);
        assert!(
            out.iter()
                .all(|a| a.args.get("kind").and_then(Cbor::as_text) != Some("verified"))
        );
        assert_eq!(r.state().mode, Mode::Idle);
        r.start();
        let rejected = r.submit(r.state().lease, 1, "advance");
        caps(&rejected, &["slow.control", "slow.route"]);
        assert_eq!(arg(&rejected[0], "kind"), "not_entered");
        // A genuinely changed authoritative local world permits tactical replanning.
        r.observe(99);
        let a = r.work(r.state().lease, 1);
        r.outcome(&a, true);
        assert_eq!(r.state().cursor.unwrap().verified_step, 1);
    }
    let mut r = Rig::default();
    let a = r.user("advance")[0].clone();
    r.surprise("policy_surprise", "advance");
    r.outcome(&a, false);
    cap(&r.user("advance"), "slow.route");
}
#[test]
fn bounded_router_fails_closed_on_oversized_batch() {
    let mut r = Rig::default();
    let events = vec![event(USER, 1, "user.request", json!({"intent":"stop"})); 65];
    assert_eq!(r.batch(&events).unwrap_err(), HostError::ResourceExhausted);
    assert!(r.files.is_empty());
}
#[test]
fn forbidden_queued_reflex_releases_cursor_after_authoritative_body_fence() {
    for (intent, uncertain) in ["wait", "stop"]
        .into_iter()
        .flat_map(|i| [false, true].map(|u| (i, u)))
    {
        let mut r = Rig::default();
        let failed = r.user(intent)[0].clone();
        r.outcome(&failed, false); // Forbid this exact operation in the unchanged world.
        let lease = r.start();
        if uncertain {
            r.work(lease, 1);
        }
        let pause = r.user(intent);
        assert_eq!(r.state().cursor.unwrap().uncertain, uncertain);
        let out = r.paused(r.state().lease, Some(&pause[1].id));
        caps(&out, &["slow.control", "slow.route"]);
        assert_eq!(arg(&out[0], "kind"), "preempted");
        assert_eq!(arg(&out[1], "reason"), "no_repeat_on_surprise");
        assert_eq!(r.field("priority"), 0);
        assert_eq!(r.field("last_attempt"), Value::Null);
        r.idle();
        assert!(r.start() > lease);
    }
}
#[test]
fn verified_stop_terminal_detaches_unrelated_surprise_from_next_stop() {
    let mut r = Rig::default();
    // Keep the authoritative world identical before and after stop: changing it
    // would change operation identity and mask a stale last_attempt ban.
    r.send(WORLD, "world.observation", json!({"state":{"stop":true}}));
    let stop = r.user("stop")[0].clone();
    r.terminal(&stop, json!({"state":{"stop":true}}));
    assert_eq!(r.field("last_attempt"), Value::Null);
    cap(&r.surprise("other", "unrelated"), "slow.route");
    cap(&r.user("stop"), "body.stop");
}

#[test]
fn claimed_progress_without_delta_is_delivered_only_as_null_evidence() {
    for (after, claimed, verified) in [(5, 1, false), (6, 2, false), (6, 1, true)] {
        let mut r = Rig::default();
        r.send(
            WORLD,
            "world.observation",
            json!({"state":{"position":0,"placed":5}}),
        );
        let lease = r.start();
        let actions = r.send(SLOW, "slow.step", json!({"lease":lease,"mission":"build","step":1,"skill":"advance","progress":{"kind":"placed","unit":"blocks"}}));
        let out = r.terminal(
            &actions[0],
            json!({"state":{"position":1,"placed":after},"evidence":{"placed":claimed}}),
        );
        let receipt = out
            .iter()
            .find(|a| {
                a.capability == "slow.control"
                    && a.args.get("kind").and_then(Cbor::as_text) == Some("verified")
            })
            .unwrap();
        let evidence = receipt.args.get("evidence").unwrap();
        assert_eq!(*evidence == Cbor::Null, !verified);
        assert_eq!(r.state().cursor.unwrap().verified_step, 1);
    }
}

#[test]
fn death_loop_fences_inflight_body_and_never_drains_to_another_act() {
    let mut r = Rig::default();
    let (_, work) = r.moving();
    for alive in [true, false, false, true, false, true] {
        let out = r.send(WORLD, "world.observation", json!({"state":{"alive":alive}}));
        no_cap(&out, "body.pause");
    }
    let out = r.send(
        WORLD,
        "world.observation",
        json!({"state":{"alive":false},"reflex":"hazard"}),
    );
    no_cap(&out, "body.avoid");
    let pause = out
        .iter()
        .find(|a| a.capability == "body.pause")
        .unwrap()
        .clone();
    assert_eq!(pause.args["action_id"].as_text(), Some(work.id.as_str()));
    let late = r.outcome(&work, true);
    no_cap(&late, "slow.control");
    let ack = r.ack(&pause);
    assert_eq!(ack.capability, "slow.control");
    assert_eq!(r.state().mode, Mode::Idle);
    no_cap(
        &r.send(WORLD, "world.observation", json!({"reflex":"hazard"})),
        "body.avoid",
    );
    cap(&r.user("stop"), "body.stop");
}

#[test]
fn repeated_failed_operation_halts_world_actuation_across_changing_observations() {
    let mut r = Rig::default();
    for position in 0..4 {
        let out = r.send(
            WORLD,
            "world.observation",
            json!({"state":{"position":position},"reflex":"hazard"}),
        );
        let action = out.iter().find(|a| a.capability == "body.avoid").unwrap();
        let failed = r.outcome(action, false);
        assert_eq!(
            failed
                .iter()
                .any(|a| a.args.get("reason").and_then(Cbor::as_text) == Some("failed_act_loop")),
            position == 3
        );
    }
    no_cap(
        &r.send(
            WORLD,
            "world.observation",
            json!({"state":{"position":4},"reflex":"hazard"}),
        ),
        "body.avoid",
    );
    cap(&r.user("stop"), "body.stop");
}

#[test]
fn a_delayed_plan_cannot_acquire_the_body_after_owner_stop() {
    let mut r = Rig::default();
    let stop = r.user("stop")[0].clone();
    r.outcome(&stop, true);
    let out = r.send(
        SLOW,
        "slow.start",
        json!({"mission":"old plan","stop_epoch":0}),
    );
    assert_eq!(out[0].args["kind"].as_text(), Some("acquisition_failed"));
    r.idle();
}
