use coglet_llm::{Admission, Completion, Gateway, Route};
use coglet_types::task_scope::{TaskBudget, TaskScopeRouter};
use serde_json::json;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[test]
fn gateway_tree_cap() {
    let mut scheduler = TaskScopeRouter::<()>::new(10).unwrap();
    let (_, root) = scheduler
        .root(
            "root".into(),
            ["llm.complete".into()].into(),
            TaskBudget {
                max_calls: 5,
                max_tokens: 100,
                deadline: Instant::now() + Duration::from_secs(60),
            },
            1,
        )
        .unwrap();
    let mut gateway = Gateway::open(
        ":memory:",
        BTreeMap::from([(
            "subscription".into(),
            Route {
                provider: "offline".into(),
                ceiling: 1,
            },
        )]),
    )
    .unwrap();
    let mut actual = 0;
    for i in 0..8 {
        let owner = format!("coglet:{i:064x}");
        let mut leaf = root.clone();
        for depth in 0..3 {
            leaf = leaf
                .child(
                    format!("{i}/{depth}"),
                    leaf.envelope().scopes.clone(),
                    leaf.envelope().budget.clone(),
                )
                .unwrap();
        }
        gateway.attach_task_scope(&owner, leaf, 10).unwrap();
        gateway.set_budget(&owner, 10).unwrap();
        gateway.enqueue_at(Admission { coglet: &owner, llm_complete_granted: true }, &json!({"id":format!("{i:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"subscription","input":{"prompt":"offline"}}), 0).unwrap();
        let result = gateway.dispatch_next(|call| {
            actual += 1;
            Ok(Completion {
                cost: 0,
                reply: json!({"request_id":call.request["id"],"status":"succeeded","output":{}}),
            })
        });
        if i < 5 {
            assert!(result.is_ok(), "{result:?}");
        } else {
            assert!(result.is_err());
        }
    }
    assert_eq!(actual, 5);
    assert_eq!(root.usage().unwrap().calls, 5);
    root.cancel().unwrap();
    assert!(root.check_active().is_err());
}

fn answer(call: &coglet_llm::Call) -> Completion {
    Completion {
        cost: 0,
        reply: json!({"request_id":call.request["id"],"status":"succeeded","output":{}}),
    }
}
#[derive(Default)]
struct Inbox(Vec<serde_json::Value>);
impl coglet_llm::driver::Receiver for Inbox {
    fn authorize(&mut self, _: &str) -> coglet_llm::Result<()> {
        Ok(())
    }
    fn deliver(&mut self, message: &serde_json::Value) -> coglet_llm::Result<()> {
        let mut line = message.clone();
        line["index"] = json!(self.0.len());
        self.0.push(line);
        Ok(())
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        Ok(self.0.iter().find(|m| m["id"] == id).map(|m| {
            let mut v = serde_json::to_vec(m).unwrap();
            v.push(b'\n');
            v
        }))
    }
}
fn root(
    scheduler: &mut TaskScopeRouter<()>,
    name: &str,
    calls: u64,
) -> coglet_types::task_scope::TaskScope {
    scheduler
        .root(
            name.into(),
            ["llm.complete".into(), "adapter.act".into()].into(),
            TaskBudget {
                max_calls: calls,
                max_tokens: 10000,
                deadline: Instant::now() + Duration::from_secs(60),
            },
            1,
        )
        .unwrap()
        .1
}
fn gateway() -> Gateway {
    Gateway::open(
        ":memory:",
        BTreeMap::from([(
            "subscription".into(),
            Route {
                provider: "offline".into(),
                ceiling: 1,
            },
        )]),
    )
    .unwrap()
}
fn bind(g: &mut Gateway, owner: &str, id: usize, scope: coglet_types::task_scope::TaskScope) {
    if g.attach_task_scope(owner, scope, 10).is_ok() {
        g.set_budget(owner, 1000).unwrap();
    }
    let request = json!({"id":format!("{id:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"subscription","input":{"prompt":"offline"}});
    g.bind_step(
        &coglet_llm::driver::StepTarget {
            coglet: owner,
            router: &format!("hub:{}", "1".repeat(64)),
            target: "offline",
            trace: "trace",
            step: id as u64,
            seq_floor: 0,
        },
        &json!({"status":"committed","llm_requests":[request]}),
        &mut Inbox::default(),
    )
    .unwrap();
}
#[test]
fn program_vtc_fairness() {
    struct Writer(Vec<String>);
    impl coglet_llm::Provider for Writer {
        fn complete(&mut self, c: &coglet_llm::Call) -> coglet_llm::Result<Completion> {
            self.0.push(c.coglet.clone());
            Ok(answer(c))
        }
    }
    let mut scheduler = TaskScopeRouter::new(100).unwrap();
    let wide = root(&mut scheduler, "wide", 100);
    let single = root(&mut scheduler, "single", 100);
    let mut g = gateway();
    let narrow = format!("coglet:{:064x}", 99);
    for i in 0..10 {
        let owner = format!("coglet:{i:064x}");
        bind(
            &mut g,
            &owner,
            i,
            wide.child(
                owner.clone(),
                wide.envelope().scopes.clone(),
                wide.envelope().budget.clone(),
            )
            .unwrap(),
        );
    }
    for i in 10..20 {
        bind(&mut g, &narrow, i, single.clone());
    }
    let mut writer = Writer(Vec::new());
    let report = g.pump(0, &mut Inbox::default(), &mut writer).unwrap();
    assert_eq!(report.dispatched.len(), 20);
    for prefix in 1..=20 {
        let n = writer.0[..prefix].iter().filter(|s| *s == &narrow).count();
        assert!(
            (prefix as isize - 2 * n as isize).abs() <= 1,
            "{:?}",
            writer.0
        );
    }
}
#[test]
fn pump_retains_receipt_after_cancellation() {
    struct Writer(coglet_types::task_scope::TaskScope);
    impl coglet_llm::Provider for Writer {
        fn complete(&mut self, c: &coglet_llm::Call) -> coglet_llm::Result<Completion> {
            self.0.cancel().unwrap();
            Ok(answer(c))
        }
    }
    let mut scheduler = TaskScopeRouter::new(10).unwrap();
    let scope = root(&mut scheduler, "receipt", 5);
    let mut g = gateway();
    let owner = format!("coglet:{:064x}", 1);
    bind(&mut g, &owner, 1, scope.clone());
    bind(&mut g, &owner, 2, scope.clone());
    let report = g
        .pump(0, &mut Inbox::default(), &mut Writer(scope.clone()))
        .unwrap();
    assert_eq!(report.dispatched, vec![format!("{:032x}", 1)]);
    assert_eq!(scope.usage().unwrap().calls, 1);
    assert!(matches!(
        g.request_state(&owner, &format!("{:032x}", 1))
            .unwrap()
            .unwrap()
            .state,
        coglet_llm::recovery::RequestState::Terminal { .. }
            | coglet_llm::recovery::RequestState::ConfirmedInbox { .. }
            | coglet_llm::recovery::RequestState::DeliveryIntent { .. }
    ));
}

#[test]
fn pump_cancellation_after_provider_preflight() {
    struct Writer {
        ready: std::sync::mpsc::Sender<()>,
        resume: std::sync::mpsc::Receiver<()>,
    }
    impl coglet_llm::Provider for Writer {
        fn complete(&mut self, _: &coglet_llm::Call) -> coglet_llm::Result<Completion> {
            panic!("cancelled provider published")
        }
        fn complete_scoped(
            &mut self,
            c: &coglet_llm::Call,
            check: &mut dyn FnMut() -> coglet_llm::Result<()>,
        ) -> coglet_llm::Result<Completion> {
            self.ready.send(()).unwrap();
            self.resume.recv().unwrap();
            check()?;
            self.complete(c)
        }
    }
    let mut scheduler = TaskScopeRouter::new(10).unwrap();
    let scope = root(&mut scheduler, "cancel", 5);
    let mut g = gateway();
    let owner = format!("coglet:{:064x}", 1);
    bind(&mut g, &owner, 1, scope.clone());
    let (ready, entered) = std::sync::mpsc::channel();
    let (resume, resumed) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let report = g
            .pump(
                0,
                &mut Inbox::default(),
                &mut Writer {
                    ready,
                    resume: resumed,
                },
            )
            .unwrap();
        assert!(report.dispatched.is_empty());
        assert_eq!(report.uncertain, vec![format!("{:032x}", 1)]);
    });
    entered.recv_timeout(Duration::from_secs(4)).unwrap();
    scope.cancel().unwrap();
    resume.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!(scope.usage().unwrap().calls, 1);
}
