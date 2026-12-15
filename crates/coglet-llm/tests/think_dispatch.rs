use coglet_llm::{
    Call, Completion, Gateway, Provider, Route,
    driver::{Receiver, StepTarget},
    recovery::RequestState,
    think_dispatch::Priority,
    think_queue::{Config, DEFAULT_RECENCY_FLOOR},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn owner(n: usize) -> String {
    format!("coglet:{n:064x}")
}
fn id(n: usize) -> String {
    format!("{n:032x}")
}
fn routes() -> BTreeMap<String, Route> {
    BTreeMap::from([(
        "model".into(),
        Route {
            provider: "offline".into(),
            ceiling: 1,
        },
    )])
}
fn gateway() -> Gateway {
    Gateway::open(":memory:", routes()).unwrap()
}
fn configure(g: &mut Gateway) {
    g.configure_think_dispatch(Config {
        max_queue: 100,
        routes: BTreeMap::from([("model".into(), 4)]),
        batch_wait_ms: 10,
        epsilon: 0.01,
        rethink_interval_ms: 1000,
        recency_floor: DEFAULT_RECENCY_FLOOR,
    })
    .unwrap();
}
#[derive(Default)]
struct Inbox {
    lines: Vec<Value>,
    denied: bool,
    calls_left: Option<usize>,
}
impl Receiver for Inbox {
    fn authorize(&mut self, _: &str) -> coglet_llm::Result<()> {
        if self.denied {
            return Err("denied".into());
        }
        if let Some(left) = &mut self.calls_left {
            if *left == 0 {
                return Err("revoked".into());
            }
            *left -= 1;
        }
        Ok(())
    }
    fn deliver(&mut self, msg: &Value) -> coglet_llm::Result<()> {
        if !self.lines.iter().any(|m| m["id"] == msg["id"]) {
            let mut m = msg.clone();
            m["index"] = json!(self.lines.len());
            self.lines.push(m);
        }
        Ok(())
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        Ok(self.lines.iter().find(|m| m["id"] == id).map(|m| {
            let mut b = serde_json::to_vec(m).unwrap();
            b.push(b'\n');
            b
        }))
    }
}
#[derive(Default)]
struct Writer {
    ids: Vec<String>,
    uncertain: bool,
}
impl Provider for Writer {
    fn complete(&mut self, c: &Call) -> coglet_llm::Result<Completion> {
        self.ids.push(c.request["id"].as_str().unwrap().into());
        if self.uncertain {
            return Err("ambiguous".into());
        }
        Ok(Completion {
            cost: 0,
            reply: json!({"request_id":c.request["id"],"status":"succeeded","output":{}}),
        })
    }
}
fn bind(g: &mut Gateway, coglet: usize, n: usize) {
    let c = owner(coglet);
    g.set_budget(&c, 100).unwrap();
    g.bind_step(&StepTarget { coglet: &c, router: &format!("hub:{}", "1".repeat(64)), target: "offline", trace: "trace", step: n as u64, seq_floor: 0 },
        &json!({"status":"committed","llm_requests":[{"id":id(n),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"model","input":{}}]}), &mut Inbox::default()).unwrap();
}
fn attach(g: &mut Gateway, c: usize, n: usize, score: f64, rank: u64) {
    g.attach_think_priority(
        0,
        &owner(c),
        &id(n),
        Priority {
            score,
            rank,
            why: "event".into(),
        },
    )
    .unwrap();
}
#[test]
fn fifty_committed_requests_dispatch_by_score_with_deterministic_ties() {
    let mut g = gateway();
    configure(&mut g);
    for n in 0..50 {
        bind(&mut g, n, n);
        attach(&mut g, n, n, (n % 5 + 1) as f64 / 5.0, (49 - n) as u64);
    }
    let mut w = Writer::default();
    let r = g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    let mut order: Vec<usize> = (0..50).collect();
    order.sort_by_key(|n| (std::cmp::Reverse(n % 5), 49 - n));
    assert_eq!(w.ids, order.into_iter().map(id).collect::<Vec<_>>());
    assert_eq!(r.dispatched.len(), 50);
    let s = g.think_dispatch_stats().unwrap();
    assert_eq!(
        (s.started, s.completed, s.running, s.queued),
        (50, 50, 0, 0)
    );
}
#[test]
fn recently_completed_coglet_yields_to_equal_score_peer() {
    let mut g = gateway();
    configure(&mut g);
    bind(&mut g, 0, 0);
    attach(&mut g, 0, 0, 1.0, 0);
    let mut w = Writer::default();
    g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    bind(&mut g, 0, 1);
    bind(&mut g, 1, 2);
    attach(&mut g, 0, 1, 1.0, 0);
    attach(&mut g, 1, 2, 1.0, 10);
    g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    assert_eq!(w.ids, vec![id(0), id(2), id(1)]);
}
#[test]
fn priority_does_not_bypass_root_virtual_service_fairness() {
    use coglet_llm::task_scope::{TaskBudget, TaskScopeRouter};
    use std::time::{Duration, Instant};
    let mut router = TaskScopeRouter::<()>::new(10).unwrap();
    let mut root = |name: &str| {
        router
            .root(
                name.into(),
                ["llm.complete".into()].into(),
                TaskBudget {
                    max_calls: 100,
                    max_tokens: 1000,
                    deadline: Instant::now() + Duration::from_secs(60),
                },
                1,
            )
            .unwrap()
            .1
    };
    let a = root("a");
    let b = root("b");
    let mut g = gateway();
    configure(&mut g);
    for n in 0..6 {
        bind(&mut g, n, n);
        g.attach_task_scope(owner(n), if n < 3 { a.clone() } else { b.clone() }, 1)
            .unwrap();
        attach(&mut g, n, n, if n < 3 { 1.0 } else { 0.1 }, n as u64);
    }
    let mut w = Writer::default();
    g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    for pair in w.ids.chunks(2) {
        assert!(pair[0] < id(3));
        assert!(pair[1] >= id(3));
    }
    assert_eq!((a.usage().unwrap().calls, b.usage().unwrap().calls), (3, 3));
}
#[test]
fn below_epsilon_request_performs_no_provider_call() {
    let mut g = gateway();
    configure(&mut g);
    bind(&mut g, 0, 0);
    attach(&mut g, 0, 0, 0.001, 0);
    let mut w = Writer::default();
    for _ in 0..2 {
        g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    }
    assert!(w.ids.is_empty());
    assert!(g.request_state(&owner(0), &id(0)).unwrap().is_none());
    assert_eq!(g.ledger(&owner(0)).unwrap().reserved, 0);
}
#[test]
fn revocation_after_queueing_denies_before_claim_and_provider_io() {
    let mut g = gateway();
    configure(&mut g);
    bind(&mut g, 0, 0);
    attach(&mut g, 0, 0, 1.0, 0);
    // Admission succeeds, dispatch-time authorization observes revocation.
    let mut inbox = Inbox {
        calls_left: Some(1),
        ..Default::default()
    };
    let mut w = Writer::default();
    let r = g.pump(0, &mut inbox, &mut w).unwrap();
    assert_eq!(r.denied, vec![id(0)]);
    assert!(w.ids.is_empty());
    assert!(matches!(
        g.request_state(&owner(0), &id(0)).unwrap().unwrap().state,
        RequestState::Queued
    ));
    assert_eq!(g.think_dispatch_stats().unwrap().running, 0);
}
#[test]
fn uncertain_request_is_never_resent() {
    let mut g = gateway();
    configure(&mut g);
    bind(&mut g, 0, 0);
    attach(&mut g, 0, 0, 1.0, 0);
    let mut w = Writer {
        uncertain: true,
        ..Default::default()
    };
    g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    for _ in 0..2 {
        assert_eq!(
            g.pump(0, &mut Inbox::default(), &mut w).unwrap().uncertain,
            vec![id(0)]
        );
    }
    assert_eq!(w.ids, vec![id(0)]);
    assert_eq!(g.ledger(&owner(0)).unwrap().reserved, 1);
}
#[test]
fn completion_and_cancellation_release_ticket_once() {
    let mut g = gateway();
    configure(&mut g);
    bind(&mut g, 0, 0);
    bind(&mut g, 1, 1);
    attach(&mut g, 0, 0, 1.0, 0);
    attach(&mut g, 1, 1, 1.0, 0);
    assert!(g.cancel_think_priority(0, &owner(1), &id(1)).unwrap());
    assert!(!g.cancel_think_priority(0, &owner(1), &id(1)).unwrap());
    let mut w = Writer::default();
    for _ in 0..2 {
        g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    }
    assert!(!g.cancel_think_priority(0, &owner(0), &id(0)).unwrap());
    let s = g.think_dispatch_stats().unwrap();
    assert_eq!(
        (s.started, s.completed, s.cancelled, s.running, s.queued),
        (1, 1, 1, 0, 0)
    );
    assert_eq!(w.ids, vec![id(0)]);
}
#[test]
fn default_unconfigured_pump_preserves_existing_order_and_recovery() {
    let path = std::env::temp_dir().join(format!(
        "think-dispatch-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut g = Gateway::open(&path, routes()).unwrap();
    bind(&mut g, 0, 3);
    bind(&mut g, 1, 1);
    let mut w = Writer {
        uncertain: true,
        ..Default::default()
    };
    g.pump(0, &mut Inbox::default(), &mut w).unwrap();
    assert_eq!(w.ids, vec![id(3), id(1)]);
    drop(g);
    let mut g = Gateway::open(&path, routes()).unwrap();
    let r = g.pump(1, &mut Inbox::default(), &mut w).unwrap();
    assert_eq!(r.uncertain, vec![id(3), id(1)]);
    assert_eq!(w.ids.len(), 2);
    assert!(g.think_dispatch_stats().is_none());
    drop(g);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn restored_authority_retries_unclaimed_request() {
    let mut gateway = gateway();
    configure(&mut gateway);
    bind(&mut gateway, 0, 0);
    attach(&mut gateway, 0, 0, 1.0, 0);
    let mut provider = Writer::default();
    let mut receiver = Inbox {
        calls_left: Some(1),
        ..Default::default()
    };
    let denied = gateway.pump(0, &mut receiver, &mut provider).unwrap();
    assert_eq!(denied.denied, vec![id(0)]);
    assert!(provider.ids.is_empty());
    assert!(matches!(
        gateway
            .request_state(&owner(0), &id(0))
            .unwrap()
            .unwrap()
            .state,
        RequestState::Queued
    ));
    receiver.calls_left = None;
    let retried = gateway.pump(1, &mut receiver, &mut provider).unwrap();
    assert_eq!(retried.dispatched, vec![id(0)]);
    let stats = gateway.think_dispatch_stats().unwrap();
    assert_eq!((stats.running, stats.queued, stats.completed), (0, 0, 1));
    assert_eq!(stats.cancelled, 0);
    assert!(
        gateway
            .attach_think_priority(
                1,
                &owner(0),
                &id(0),
                Priority {
                    score: 1.0,
                    rank: 0,
                    why: "retry".into(),
                }
            )
            .unwrap_err()
            .contains("already claimed")
    );
}
