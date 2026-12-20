use coglet_fast_loop::policy::*;

fn inbox_event(
    d: &GuardedLoop<Counter>,
    h: &mut MemoryHost,
    sender: &str,
    kind: &str,
    payload: Value,
) -> Result<(), HostError> {
    let index = h
        .files
        .get(INBOX_PATH)
        .map_or(0, |b| b.iter().filter(|b| **b == b'\n').count());
    let row = json!({"index":index,"id":format!("{:032x}",index+100),"sender":sender,"event":{
        "source":sender,"kind":kind,"seq":index+1,"logical_time":1,
        "correlation_id":"00000000000000000000000000000001","payload":payload}});
    let bytes = h.files.entry(INBOX_PATH.into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    d.wake(
        &mut Context::new(h, 1, 1, 42),
        &[event("runtime.inbox", json!({"index":index}))],
    )
}
#[test]
fn global_never_happen_triggers_without_pending_action_and_survives_verified_prediction() {
    for pending in [false, true] {
        let d = driver();
        let mut h = MemoryHost::default();
        inbox_event(&d,&mut h,AUTH,POLICY_INSTALL_KIND,json!({"version":1,"policy":1,
            "slow_required":[],"set_aside":[],"not_expected":[{"predicate":"Equals","pointer":"/count","value":1}]})).unwrap();
        if pending {
            tick(&d, &mut h, 1, 0);
        }
        tick(&d, &mut h, 2, 1);
        let s = state(&h);
        assert!(s.invariant_surprise);
        assert!(s.last_surprise.unwrap().not_expected.is_some());
        assert!(!h.calls.contains(&Operation::Emit));
        if pending {
            assert_eq!(s.forbidden_actions.len(), 1);
            tick(&d, &mut h, 3, 0);
            assert!(!h.calls.contains(&Operation::Emit));
        }
    }
}
#[test]
fn global_invariants_are_bounded_and_foreign_installs_cannot_set_them() {
    for n in [12, 13] {
        let d = driver();
        let mut h = MemoryHost::default();
        let invariants = vec![json!({"predicate":"Present","pointer":"/bad"}); n];
        assert_eq!(
            inbox_event(
                &d,
                &mut h,
                AUTH,
                POLICY_INSTALL_KIND,
                json!({"version":1,"policy":1,
            "slow_required":[],"set_aside":[],"not_expected":invariants})
            )
            .is_ok(),
            n == 12
        );
    }
}
#[test]
fn set_aside_requires_authenticated_inbox_and_is_cumulative_and_replay_safe() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    d.wake(
        &mut Context::new(&mut h, 1, 1, 42),
        &[event(SET_ASIDE_KIND, json!({"ids":["increment"]}))],
    )
    .unwrap();
    assert!(state(&h).set_aside_ids.is_empty());
    inbox_event(&d, &mut h, ME, SET_ASIDE_KIND, json!({"ids":["increment"]})).unwrap();
    assert!(state(&h).set_aside_ids.is_empty());
    inbox_event(
        &d,
        &mut h,
        AUTH,
        SET_ASIDE_KIND,
        json!({"ids":["increment","increment"]}),
    )
    .unwrap();
    assert_eq!(state(&h).set_aside_ids, vec!["increment"]);
    install(&d, &mut h, 10, 1, json!([]), json!([]), AUTH);
    tick(&d, &mut h, 11, 0);
    assert!(!h.calls.contains(&Operation::Emit));
    assert_eq!(state(&h).set_aside_ids, vec!["increment"]);
}
#[test]
fn tried_kind_blocks_argument_tweaking_across_policy_installs_in_named_situation() {
    let d = driver();
    let mut h = MemoryHost::default();
    for n in 0..3 {
        install(&d, &mut h, n * 3, n as i64 + 1, json!([]), json!([]), AUTH);
        d.wake(
            &mut Context::new(&mut h, 1, 1, 42),
            &[event(
                "counter.state",
                json!({"count":0,"situation":"stuck"}),
            )],
        )
        .unwrap();
        d.wake(
            &mut Context::new(&mut h, 2, 2, 42),
            &[event(
                "counter.state",
                json!({"count":0,"situation":"stuck"}),
            )],
        )
        .unwrap();
    }
    install(&d, &mut h, 20, 100, json!([]), json!([]), AUTH);
    h.calls.clear();
    d.wake(
        &mut Context::new(&mut h, 3, 3, 42),
        &[event(
            "counter.state",
            json!({"count":0,"situation":"stuck"}),
        )],
    )
    .unwrap();
    assert!(!h.calls.contains(&Operation::Emit));
}

use coglet_fast_loop::{Budget, Exhausted};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ME: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const AUTH: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
#[derive(Clone, Default)]
struct MemoryHost {
    files: BTreeMap<String, Vec<u8>>,
    calls: Vec<Operation>,
    refuse: bool,
}
impl Host for MemoryHost {
    fn call(&mut self, op: Operation, _: &[u8]) -> i32 {
        self.calls.push(op);
        if op == Operation::Llm && self.refuse {
            3
        } else {
            0
        }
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
        Ok(self.files.get(p).map(|b| {
            b.iter()
                .skip(offset as usize)
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
#[test]
fn missing_sensing_is_recorded_without_an_extra_model_request() {
    let d = driver();
    let mut h = MemoryHost::default();
    // Seed a valid outstanding prediction through persisted state to isolate
    // sensing evidence from the separate surprise action-ban mechanism.
    let a = PredictedAction {
        kind: "counter.add".into(),
        rule: "increment".into(),
        args: Default::default(),
        expected: ExpectedResult::Present {
            pointer: "/count".into(),
        },
    };
    let surface = SurfaceState {
        last_sensed: Some(json!({"count": 0})),
        last_action: Some(a.clone()),
        last_expected: Some(a.expected.clone()),
        ..Default::default()
    };
    h.files.insert(
        SURFACE_STATE_PATH.into(),
        serde_json::to_vec(&surface).unwrap(),
    );
    tick(&d, &mut h, 1, 1);
    let surface = SurfaceState {
        last_sensed: Some(json!({"count": 0})),
        last_action: Some(a.clone()),
        last_expected: Some(a.expected.clone()),
        ..serde_json::from_slice(&h.files[SURFACE_STATE_PATH]).unwrap()
    };
    h.files.insert(
        SURFACE_STATE_PATH.into(),
        serde_json::to_vec(&surface).unwrap(),
    );
    tick(&d, &mut h, 2, 2);
    assert_eq!(
        h.calls.iter().filter(|op| **op == Operation::Log).count(),
        1
    );
    assert_eq!(
        h.calls.iter().filter(|op| **op == Operation::Llm).count(),
        0
    );
}
struct Counter;
impl GuardedController for Counter {
    type Policy = i64;
    fn observation_kind(&self) -> &str {
        "counter.state"
    }
    fn fast_step(
        &self,
        obs: &Value,
        p: &i64,
        _: &SurfaceState,
        b: &mut Budget,
    ) -> Result<Option<PredictedAction>, Exhausted> {
        b.charge(1)?;
        Ok(Some(PredictedAction {
            kind: "counter.add".into(),
            rule: "increment".into(),
            args: serde_json::from_value(json!({"delta":p,"from":obs["count"]})).unwrap(),
            expected: ExpectedResult::Equals {
                pointer: "/count".into(),
                value: json!(obs["count"].as_i64().unwrap() + p),
            },
        }))
    }
}
fn driver() -> GuardedLoop<Counter> {
    GuardedLoop::new(
        Counter,
        GuardedConfig {
            coglet: ME.into(),
            policy_authority: AUTH.into(),
            llm_sender: AUTH.into(),
            route: "planner".into(),
            tick_budget: 8,
            request_timeout_ticks: 1,
            action_deadline_us: 1000,
        },
    )
}
fn event(kind: &str, p: Value) -> Event {
    serde_json::from_value(json!({"source":ME,"kind":kind,"seq":1,"logical_time":1,"payload":p,"correlation_id":"00000000000000000000000000000001"})).unwrap()
}
fn tick(d: &GuardedLoop<Counter>, h: &mut MemoryHost, n: u64, count: i64) {
    h.calls.clear();
    d.wake(
        &mut Context::new(h, n, n, 42),
        &[event("counter.state", json!({"count":count}))],
    )
    .unwrap();
}
fn install(
    d: &GuardedLoop<Counter>,
    h: &mut MemoryHost,
    n: u64,
    p: i64,
    slow: Value,
    set: Value,
    sender: &str,
) {
    let old = h
        .files
        .get(INBOX_PATH)
        .map_or(0, |v| v.iter().filter(|&&b| b == b'\n').count());
    let row = json!({"index":old,"id":format!("{:032x}",n+10),"sender":sender,"event":{"source":sender,"kind":POLICY_INSTALL_KIND,"seq":n+1,"logical_time":n,"correlation_id":format!("{:032x}",n+10),"payload":{"version":n+1,"policy":p,"slow_required":slow,"set_aside":set}}});
    let bytes = h.files.entry(INBOX_PATH.into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    d.wake(
        &mut Context::new(h, n, n, 42),
        &[event(
            "runtime.inbox",
            json!({"index":old,"id":format!("{:032x}",n+10)}),
        )],
    )
    .unwrap();
}
fn state(h: &MemoryHost) -> SurfaceState {
    serde_json::from_slice(&h.files[SURFACE_STATE_PATH]).unwrap()
}
#[test]
fn llm_advice_cannot_install_policy() {
    let d = driver();
    let mut h = MemoryHost::default();
    tick(&d, &mut h, 0, 0);
    let request_id = state(&h).pending.unwrap().request_id;
    let row = json!({"index":0,"id":"0000000000000000000000000000000a","sender":AUTH,"event":{"source":AUTH,"kind":"llm.reply","seq":1,"logical_time":1,"correlation_id":"00000000000000000000000000000001","payload":{"request_id":request_id,"status":"succeeded","output":{"version":99,"policy":42,"slow_required":[],"set_aside":[]}}}});
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    h.files.insert(INBOX_PATH.into(), bytes);
    d.wake(
        &mut Context::new(&mut h, 1, 1, 42),
        &[event(
            "runtime.inbox",
            json!({"index":0,"id":"0000000000000000000000000000000a"}),
        )],
    )
    .unwrap();
    let p: PolicyState<i64> = serde_json::from_slice(&h.files[POLICY_STATE_PATH]).unwrap();
    assert!(p.current().is_none());
    assert!(state(&h).pending.is_none());
}
#[test]
fn malformed_or_floating_point_checkpoint_fails_closed() {
    let d = driver();
    let mut h = MemoryHost::default();
    let mut checkpoint = serde_json::to_value(SurfaceState::default()).unwrap();
    checkpoint["last_sensed"] = json!({"x":1.25});
    h.files.insert(
        SURFACE_STATE_PATH.into(),
        serde_json::to_vec(&checkpoint).unwrap(),
    );
    assert!(
        d.wake(
            &mut Context::new(&mut h, 0, 0, 42),
            &[event("counter.state", json!({"count":0}))]
        )
        .is_err()
    );
    assert!(h.calls.is_empty());
}
#[test]
fn verified_expected_result_executes_without_llm() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    tick(&d, &mut h, 1, 0);
    assert_eq!(h.calls, vec![Operation::Emit]);
    tick(&d, &mut h, 2, 1);
    assert_eq!(h.calls, vec![Operation::Emit]);
    assert!(state(&h).last_surprise.is_none());
}
#[test]
fn surprise_never_repeats_and_escalates() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    tick(&d, &mut h, 1, 0);
    tick(&d, &mut h, 2, 0);
    assert_eq!(h.calls, vec![Operation::Llm]);
    assert!(state(&h).last_surprise.is_some());
    tick(&d, &mut h, 3, 0);
    assert!(!h.calls.contains(&Operation::Emit));
}
#[test]
fn slow_required_and_set_aside_abstain_and_escalate() {
    for (slow, set) in [
        (json!(["counter.add"]), json!([])),
        (json!([]), json!(["increment"])),
    ] {
        let d = driver();
        let mut h = MemoryHost::default();
        install(&d, &mut h, 0, 1, slow, set, AUTH);
        tick(&d, &mut h, 1, 0);
        assert_eq!(h.calls, vec![Operation::Llm]);
    }
}
#[test]
fn rollback_restores_previous_offline() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    install(&d, &mut h, 1, 2, json!([]), json!([]), AUTH);
    let mut p: PolicyState<i64> = serde_json::from_slice(&h.files[POLICY_STATE_PATH]).unwrap();
    assert!(p.rollback());
    assert_eq!(p.current().unwrap().policy, 1);
    assert!(!p.rollback());
}
#[test]
fn foreign_and_duplicate_policy_updates_are_ignored() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), ME);
    tick(&d, &mut h, 1, 0);
    assert_eq!(h.calls, vec![Operation::Llm]);
    install(&d, &mut h, 2, 2, json!([]), json!([]), AUTH);
    install(&d, &mut h, 2, 99, json!([]), json!([]), AUTH);
    let p: PolicyState<i64> = serde_json::from_slice(&h.files[POLICY_STATE_PATH]).unwrap();
    assert_eq!(p.current().unwrap().policy, 2);
}
#[test]
fn surprise_limit_rolls_back_when_requests_refused_or_timed_out() {
    for refused in [true, false] {
        let d = driver();
        let mut h = MemoryHost {
            refuse: refused,
            ..Default::default()
        };
        install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
        install(&d, &mut h, 1, 2, json!([]), json!([]), AUTH);
        for (n, count) in [(2, 0), (3, 10), (4, 10), (5, 20), (6, 20), (7, 30)] {
            tick(&d, &mut h, n, count);
        }
        let p: PolicyState<i64> = serde_json::from_slice(&h.files[POLICY_STATE_PATH]).unwrap();
        assert_eq!(p.current().unwrap().policy, 1, "refused={refused}");
        assert!(p.previous().is_none());
        assert_eq!(state(&h).forbidden_actions.len(), 3);
    }
}
#[test]
fn dynamic_set_aside_seam_forces_abstention() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    let mut s = state(&h);
    s.set_aside_ids.push("increment".into());
    h.files
        .insert(SURFACE_STATE_PATH.into(), serde_json::to_vec(&s).unwrap());
    tick(&d, &mut h, 1, 0);
    assert_eq!(h.calls, vec![Operation::Llm]);
}
#[test]
fn typed_predicates_check_missing_changed_present_and_hash() {
    let before = json!({"x":1});
    let after = json!({"x":2});
    assert!(
        ExpectedResult::Changed {
            pointer: "/x".into()
        }
        .verify(&before, &after)
    );
    assert!(
        !ExpectedResult::Changed {
            pointer: "/missing".into()
        }
        .verify(&before, &after)
    );
    assert!(
        ExpectedResult::Present {
            pointer: "/x".into()
        }
        .verify(&before, &after)
    );
    assert!(
        !ExpectedResult::Equals {
            pointer: "/missing".into(),
            value: Value::Null
        }
        .verify(&before, &after)
    );
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&after).unwrap()));
    assert!(ExpectedResult::ObservationHash { sha256: digest }.verify(&before, &after));
    assert!(
        !ExpectedResult::ObservationHash {
            sha256: "bad".into()
        }
        .verify(&before, &after)
    );
}
#[test]
fn malformed_inbox_range_cannot_partially_install() {
    let d = driver();
    let mut h = MemoryHost::default();
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    let before = h.files[POLICY_STATE_PATH].clone();
    h.files
        .get_mut(INBOX_PATH)
        .unwrap()
        .extend_from_slice(b"{}\n");
    assert!(
        d.wake(
            &mut Context::new(&mut h, 1, 1, 42),
            &[event(
                "runtime.inbox",
                json!({"index":1,"id":"00000000000000000000000000000001"})
            )]
        )
        .is_err()
    );
    assert_eq!(h.files[POLICY_STATE_PATH], before);
}
#[test]
fn same_batch_observations_do_not_verify_staged_actions() {
    for last in [0, 1] {
        let d = driver();
        let mut h = MemoryHost::default();
        install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
        h.calls.clear();
        d.wake(
            &mut Context::new(&mut h, 1, 1, 42),
            &[
                event("counter.state", json!({"count":0})),
                event("counter.state", json!({"count":last})),
            ],
        )
        .unwrap();
        assert_eq!(h.calls, vec![Operation::Emit]);
        let s = state(&h);
        assert!(s.last_surprise.is_none());
        assert!(s.forbidden_actions.is_empty());
        assert_eq!(s.last_sensed, Some(json!({"count":last})));
        assert_eq!(
            s.last_expected,
            Some(ExpectedResult::Equals {
                pointer: "/count".into(),
                value: json!(last + 1)
            })
        );
        tick(&d, &mut h, 2, last + 1);
        assert_eq!(h.calls, vec![Operation::Emit]);
    }
}
#[test]
fn predecessor_failure_cannot_rollback_untried_successor() {
    let d = driver();
    let mut h = MemoryHost {
        refuse: true,
        ..Default::default()
    };
    install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
    install(&d, &mut h, 1, 2, json!([]), json!([]), AUTH);
    for (n, count) in [(2, 0), (3, 10), (4, 10), (5, 20), (6, 20)] {
        tick(&d, &mut h, n, count);
    }
    assert_eq!(state(&h).surprises_in_a_row, 2);
    install(&d, &mut h, 7, 3, json!([]), json!([]), AUTH);
    tick(&d, &mut h, 8, 30);
    let p: PolicyState<i64> = serde_json::from_slice(&h.files[POLICY_STATE_PATH]).unwrap();
    assert_eq!(p.current().unwrap().policy, 3);
    assert_eq!(p.previous().unwrap().policy, 2);
    assert_eq!(state(&h).surprises_in_a_row, 0);
    assert_eq!(state(&h).forbidden_actions.len(), 3);
    assert!(state(&h).last_surprise.is_some());
}
#[test]
fn deterministic_state_and_effect_replay() {
    let run = || {
        let d = driver();
        let mut h = MemoryHost::default();
        install(&d, &mut h, 0, 1, json!([]), json!([]), AUTH);
        tick(&d, &mut h, 1, 0);
        tick(&d, &mut h, 2, 0);
        (h.files, h.calls)
    };
    assert_eq!(run(), run());
}
