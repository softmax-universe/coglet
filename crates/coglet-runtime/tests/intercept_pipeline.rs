//! Router/Adapter intercept pipeline: ordering, fail-closed and audit trace.
use coglet_runtime::intercept::*;
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct FakeClock(AtomicU64);
impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn pipeline(clock: Arc<FakeClock>) -> Pipeline {
    Pipeline::with_parts(MemoryTrace::new(64), clock, 50)
}
fn clock() -> Arc<FakeClock> {
    Arc::new(FakeClock(AtomicU64::new(0)))
}
fn reference(p: &mut Pipeline) {
    p.push(AllowlistInterceptor::new([(
        "c1".to_string(),
        "mac".to_string(),
        Actions::Only(BTreeSet::from(["say".to_string()])),
    )]))
    .unwrap();
    p.push(BudgetInterceptor::new([("c1".to_string(), 100)]))
        .unwrap();
}

/// Scripted interceptor for ordering and failure modes.
enum Mode {
    Allow,
    Deny,
    Err,
    Panic,
    Slow(u64),
    CommitPanic,
}
struct Probe {
    name: &'static str,
    mode: Mode,
    clock: Arc<FakeClock>,
    log: Arc<std::sync::Mutex<Vec<String>>>,
}
impl Interceptor for Probe {
    fn name(&self) -> &str {
        self.name
    }
    fn applies(&self, _: Boundary) -> bool {
        true
    }
    fn check(&self, _: &Call, _: &Deadline) -> Result<Verdict, String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("check:{}", self.name));
        match self.mode {
            Mode::Allow | Mode::CommitPanic => Ok(Verdict::Allow),
            Mode::Deny => Ok(Verdict::Deny("no".into())),
            Mode::Err => Err("boom".into()),
            Mode::Panic => panic!("interceptor bug"),
            Mode::Slow(ms) => {
                self.clock.0.fetch_add(ms, Ordering::SeqCst);
                Ok(Verdict::Allow)
            }
        }
    }
    fn commit(&mut self, _: &Call) {
        self.log
            .lock()
            .unwrap()
            .push(format!("commit:{}", self.name));
        if matches!(self.mode, Mode::CommitPanic) {
            panic!("commit bug");
        }
    }
}

type Log = Arc<std::sync::Mutex<Vec<String>>>;
fn probe(name: &'static str, mode: Mode, clock: &Arc<FakeClock>, log: &Log) -> Probe {
    Probe {
        name,
        mode,
        clock: clock.clone(),
        log: log.clone(),
    }
}

fn act(coglet: &str, adapter: &str, action: &str) -> Call {
    Call::adapter_act(coglet, adapter, action, &json!({"text": "hi"}))
}
fn llm(coglet: &str, units: u64) -> Call {
    Call::llm_complete(coglet, "m1", units, &json!({"prompt": "secret prompt"}))
}

#[test]
fn disallowed_adapter_act_is_denied_with_trace_record() {
    let mut p = pipeline(clock());
    reference(&mut p);
    assert!(p.evaluate(&act("c1", "mac", "say")).is_allow());
    for bad in [
        act("c1", "mac", "shell"),
        act("c1", "other", "say"),
        act("c2", "mac", "say"),
    ] {
        let Decision::Deny(d) = p.evaluate(&bad) else {
            panic!("must deny {bad:?}")
        };
        assert_eq!(d.interceptor, AllowlistInterceptor::NAME);
        assert_eq!(d.kind, DenyKind::Policy);
    }
    let records = p.sink().records();
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].outcome, "allow");
    let denied = &records[1];
    assert_eq!(denied.kind, "intercept.decision");
    assert_eq!(denied.outcome, "deny");
    assert_eq!(denied.boundary, Boundary::AdapterAct);
    assert_eq!(denied.action.as_deref(), Some("shell"));
    assert_eq!(denied.interceptor.as_deref(), Some("adapter_allowlist"));
    assert_eq!(denied.deny_kind, Some(DenyKind::Policy));
    assert_eq!(denied.to_value()["boundary"], "adapter.act");
    assert_eq!(denied.to_value()["deny_kind"], "policy");
    let seqs: Vec<_> = records.iter().map(|r| r.seq).collect();
    assert_eq!(seqs, [0, 1, 2, 3]);
}

#[test]
fn over_budget_llm_complete_is_denied_and_does_not_charge() {
    let mut p = pipeline(clock());
    reference(&mut p);
    assert!(p.evaluate(&llm("c1", 60)).is_allow());
    let Decision::Deny(d) = p.evaluate(&llm("c1", 41)) else {
        panic!("over budget must deny")
    };
    assert_eq!(
        (d.interceptor.as_str(), d.kind),
        ("budget", DenyKind::Policy)
    );
    assert!(d.reason.contains("budget exceeded"));
    // The denied call consumed nothing: exactly the remaining 40 still fit.
    assert!(p.evaluate(&llm("c1", 40)).is_allow());
    assert!(!p.evaluate(&llm("c1", 1)).is_allow());
    // No configured budget and u64 overflow both deny.
    assert!(!p.evaluate(&llm("unknown", 1)).is_allow());
    assert!(!p.evaluate(&llm("c1", u64::MAX)).is_allow());
    let r = p.sink().records();
    assert_eq!(r[1].outcome, "deny");
    assert_eq!(r[1].units, 41);
    assert_eq!(r[1].coglet, "c1");
}

#[test]
fn trace_holds_payload_digest_never_payload() {
    let mut p = pipeline(clock());
    reference(&mut p);
    p.evaluate(&llm("c1", 1000));
    let text = serde_json::to_string(&p.sink().records()[0].to_value()).unwrap();
    assert!(!text.contains("secret prompt"));
    assert_eq!(p.sink().records()[0].payload_sha256.len(), 64);
    // Same payload, same digest; different payload, different digest.
    assert_eq!(llm("c1", 1).payload_sha256, llm("c2", 9).payload_sha256);
    assert_ne!(
        llm("c1", 1).payload_sha256,
        Call::llm_complete("c1", "m1", 1, &json!({"prompt": "other"})).payload_sha256
    );
}

#[test]
fn interceptors_only_see_their_boundaries() {
    let mut p = pipeline(clock());
    reference(&mut p);
    // Reference interceptors do not apply to manage.patch: allowed and traced.
    let patch = Call::manage_patch("c1", "c2", &json!({"p": 1}));
    assert!(p.evaluate(&patch).is_allow());
    assert_eq!(p.sink().records()[0].boundary, Boundary::ManagePatch);
    // Budget is not consulted for adapter.act; allowlist not for llm.complete.
    assert!(p.evaluate(&llm("c1", 1)).is_allow());
    assert!(p.evaluate(&act("c1", "mac", "say")).is_allow());
}

#[test]
fn interceptors_run_in_order_and_first_denial_wins() {
    let (c, log) = (clock(), Log::default());
    let mut p = pipeline(c.clone());
    p.push(probe("a", Mode::Allow, &c, &log)).unwrap();
    p.push(probe("b", Mode::Deny, &c, &log)).unwrap();
    p.push(probe("c", Mode::Deny, &c, &log)).unwrap();
    let Decision::Deny(d) = p.evaluate(&llm("c1", 1)) else {
        panic!()
    };
    assert_eq!((d.interceptor.as_str(), d.index), ("b", 1));
    // "c" never ran and nothing committed after a denial.
    assert_eq!(*log.lock().unwrap(), ["check:a", "check:b"]);
}

#[test]
fn commit_runs_in_order_only_after_all_allow() {
    let (c, log) = (clock(), Log::default());
    let mut p = pipeline(c.clone());
    p.push(probe("a", Mode::Allow, &c, &log)).unwrap();
    p.push(probe("b", Mode::Allow, &c, &log)).unwrap();
    assert!(p.evaluate(&llm("c1", 1)).is_allow());
    assert_eq!(
        *log.lock().unwrap(),
        ["check:a", "check:b", "commit:a", "commit:b"]
    );
}

#[test]
fn interceptor_error_denies_fail_closed_with_record() {
    let (c, log) = (clock(), Log::default());
    let mut p = pipeline(c.clone());
    p.push(probe("flaky", Mode::Err, &c, &log)).unwrap();
    let Decision::Deny(d) = p.evaluate(&act("c1", "mac", "say")) else {
        panic!("error must deny")
    };
    assert_eq!((d.kind, d.reason.as_str()), (DenyKind::Error, "boom"));
    let r = &p.sink().records()[0];
    assert_eq!((r.outcome, r.deny_kind), ("deny", Some(DenyKind::Error)));
    assert_eq!(r.interceptor.as_deref(), Some("flaky"));
}

#[test]
fn interceptor_panic_denies_and_pipeline_stays_usable() {
    let (c, log) = (clock(), Log::default());
    let mut p = pipeline(c.clone());
    p.push(probe("bug", Mode::Panic, &c, &log)).unwrap();
    for _ in 0..2 {
        let Decision::Deny(d) = p.evaluate(&llm("c1", 1)) else {
            panic!("panic must deny")
        };
        assert_eq!(d.kind, DenyKind::Panic);
    }
    assert_eq!(p.sink().records().len(), 2);
    assert!(
        p.sink()
            .records()
            .iter()
            .all(|r| r.deny_kind == Some(DenyKind::Panic))
    );
}

#[test]
fn commit_panic_denies() {
    let (c, log) = (clock(), Log::default());
    let mut p = pipeline(c.clone());
    p.push(probe("bad_commit", Mode::CommitPanic, &c, &log))
        .unwrap();
    let Decision::Deny(d) = p.evaluate(&llm("c1", 1)) else {
        panic!("commit panic must deny")
    };
    assert_eq!(
        (d.kind, d.interceptor.as_str()),
        (DenyKind::Panic, "bad_commit")
    );
    assert_eq!(p.sink().records()[0].outcome, "deny");
}

#[test]
fn overrun_denies_as_timeout_but_in_budget_allows() {
    let (c, log) = (clock(), Log::default());
    let mut p = pipeline(c.clone()); // limit 50 ms
    p.push(probe("slow", Mode::Slow(50), &c, &log)).unwrap();
    assert!(
        p.evaluate(&llm("c1", 1)).is_allow(),
        "exactly at limit is ok"
    );
    let mut q = pipeline(c.clone());
    q.push(probe("slow", Mode::Slow(51), &c, &log)).unwrap();
    let Decision::Deny(d) = q.evaluate(&llm("c1", 1)) else {
        panic!("overrun must deny")
    };
    assert_eq!(d.kind, DenyKind::Timeout);
    assert_eq!(q.sink().records()[0].deny_kind, Some(DenyKind::Timeout));
}

#[test]
fn full_trace_denies_even_an_allowed_call() {
    let mut p = Pipeline::with_parts(MemoryTrace::new(1), clock(), 50);
    reference(&mut p);
    assert!(p.evaluate(&act("c1", "mac", "say")).is_allow());
    let Decision::Deny(d) = p.evaluate(&act("c1", "mac", "say")) else {
        panic!("unrecorded allow must deny")
    };
    assert_eq!(d.kind, DenyKind::Audit);
    assert_eq!(p.sink().records().len(), 1);
}

#[test]
fn registration_rejects_empty_and_duplicate_names() {
    let mut p = pipeline(clock());
    reference(&mut p);
    assert!(p.push(AllowlistInterceptor::new([])).is_err());
    let (c, log) = (clock(), Log::default());
    assert!(p.push(probe("", Mode::Allow, &c, &log)).is_err());
}

#[test]
fn empty_pipeline_allows_and_records() {
    let mut p = pipeline(clock());
    assert!(p.evaluate(&llm("c1", 5)).is_allow());
    assert_eq!(p.sink().records()[0].outcome, "allow");
}

#[test]
fn long_reason_is_truncated_in_trace() {
    struct Wordy;
    impl Interceptor for Wordy {
        fn name(&self) -> &str {
            "wordy"
        }
        fn applies(&self, _: Boundary) -> bool {
            true
        }
        fn check(&self, _: &Call, _: &Deadline) -> Result<Verdict, String> {
            Err("x".repeat(10_000))
        }
    }
    let mut p = pipeline(clock());
    p.push(Wordy).unwrap();
    p.evaluate(&llm("c1", 1));
    assert_eq!(p.sink().records()[0].reason.as_ref().unwrap().len(), 200);
}

#[test]
fn applicability_panic_denies_with_cached_name_and_trace() {
    struct BadMetadata(AtomicU64);
    impl Interceptor for BadMetadata {
        fn name(&self) -> &str {
            assert_eq!(
                self.0.fetch_add(1, Ordering::SeqCst),
                0,
                "name queried twice"
            );
            "bad_metadata"
        }
        fn applies(&self, _: Boundary) -> bool {
            panic!("applicability bug")
        }
        fn check(&self, _: &Call, _: &Deadline) -> Result<Verdict, String> {
            panic!("must not check")
        }
    }
    let mut p = pipeline(clock());
    p.push(BadMetadata(AtomicU64::new(0))).unwrap();
    for _ in 0..2 {
        let Decision::Deny(d) = p.evaluate(&llm("c1", 0)) else {
            panic!("must deny applicability panic")
        };
        assert_eq!(d.kind, DenyKind::Panic);
        assert_eq!(d.interceptor, "bad_metadata");
    }
    assert_eq!(p.sink().records().len(), 2);
    assert!(
        p.sink()
            .records()
            .iter()
            .all(|r| r.deny_kind == Some(DenyKind::Panic))
    );
}

#[test]
fn missing_budget_denies_even_zero_units() {
    let mut p = pipeline(clock());
    p.push(BudgetInterceptor::new([("configured".into(), 0)]))
        .unwrap();
    let Decision::Deny(d) = p.evaluate(&llm("unknown", 0)) else {
        panic!("missing budget must deny")
    };
    assert_eq!(d.kind, DenyKind::Policy);
    assert_eq!(p.sink().records()[0].outcome, "deny");
    assert!(p.evaluate(&llm("configured", 0)).is_allow());
}

#[test]
fn cooperative_interceptor_observes_deadline_expiry() {
    struct Polite(Arc<FakeClock>);
    impl Interceptor for Polite {
        fn name(&self) -> &str {
            "polite"
        }
        fn applies(&self, _: Boundary) -> bool {
            true
        }
        fn check(&self, _: &Call, deadline: &Deadline) -> Result<Verdict, String> {
            assert!(!deadline.expired());
            self.0.0.fetch_add(51, Ordering::SeqCst);
            assert!(deadline.expired());
            Err("gave up at deadline".into())
        }
    }
    let c = clock();
    let mut p = pipeline(c.clone());
    p.push(Polite(c)).unwrap();
    let Decision::Deny(d) = p.evaluate(&llm("c1", 1)) else {
        panic!("must deny")
    };
    assert_eq!(d.reason, "gave up at deadline");
}
