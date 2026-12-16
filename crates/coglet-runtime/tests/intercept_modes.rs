//! Per-interceptor observe/enforce rollout through the public intercept API.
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

/// Sink that refuses everything once `fail_from` records exist.
struct FlakySink {
    kept: Vec<TraceRecord>,
    fail_from: usize,
}
impl TraceSink for FlakySink {
    fn record(&mut self, record: TraceRecord) -> Result<(), String> {
        if self.kept.len() >= self.fail_from {
            return Err("sink down".into());
        }
        self.kept.push(record);
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Fault {
    Deny,
    Err,
    Panic,
    Slow,
    CommitPanic,
}
/// Refuses every call in the configured way; `observable` is explicit.
struct Refuser {
    name: &'static str,
    fault: Fault,
    observable: bool,
    clock: Arc<FakeClock>,
}
impl Interceptor for Refuser {
    fn name(&self) -> &str {
        self.name
    }
    fn applies(&self, _: Boundary) -> bool {
        true
    }
    fn check(&self, _: &Call, _: &Deadline) -> Result<Verdict, String> {
        match self.fault {
            Fault::Deny => Ok(Verdict::Deny("nope".into())),
            Fault::Err => Err("boom".into()),
            Fault::Panic => panic!("bug"),
            Fault::Slow => {
                self.clock.0.fetch_add(100, Ordering::SeqCst);
                Ok(Verdict::Allow)
            }
            Fault::CommitPanic => Ok(Verdict::Allow),
        }
    }
    fn commit(&mut self, _: &Call) {
        if matches!(self.fault, Fault::CommitPanic) {
            panic!("commit bug");
        }
    }
    fn observable(&self) -> bool {
        self.observable
    }
}
fn refuser(fault: Fault, clock: &Arc<FakeClock>) -> Refuser {
    Refuser {
        name: "refuser",
        fault,
        observable: true,
        clock: clock.clone(),
    }
}
fn clock() -> Arc<FakeClock> {
    Arc::new(FakeClock(AtomicU64::new(0)))
}
fn pipeline(clock: &Arc<FakeClock>) -> Pipeline {
    Pipeline::with_parts(MemoryTrace::new(64), clock.clone(), 50)
}
fn act(adapter: &str, action: &str) -> Call {
    Call::adapter_act("c1", adapter, action, &json!({"text": "private body"}))
}
fn llm(units: u64) -> Call {
    Call::llm_complete("c1", "m1", units, &json!({"prompt": "private prompt"}))
}

#[test]
fn observe_audits_would_deny_then_enforce_blocks_the_same_call() {
    let budget = || BudgetInterceptor::new([("c1".to_string(), 10)]);
    // Observe: over-budget llm call proceeds and is audited as would_deny.
    let mut p = pipeline(&clock());
    p.push_with_mode(budget(), InterceptMode::Observe).unwrap();
    assert!(p.evaluate(&llm(11)).is_allow());
    let r = p.sink().records();
    assert_eq!(r.len(), 2);
    assert_eq!(
        (r[0].kind, r[0].outcome, r[0].interceptor.as_deref()),
        ("intercept.observed", "would_deny", Some("budget"))
    );
    assert_eq!(r[0].deny_kind, Some(DenyKind::Policy));
    assert!(r[0].reason.as_ref().unwrap().contains("budget exceeded"));
    assert_eq!((r[1].kind, r[1].outcome), ("intercept.decision", "allow"));
    assert_eq!(r[0].payload_sha256, r[1].payload_sha256);
    assert_eq!(r[0].to_value()["outcome"], "would_deny");
    let text = serde_json::to_string(&r[0].to_value()).unwrap();
    assert!(!text.contains("private prompt"));

    // Enforce: the identical call is denied deterministically.
    let mut q = pipeline(&clock());
    q.push_with_mode(budget(), InterceptMode::Enforce).unwrap();
    let Decision::Deny(d) = q.evaluate(&llm(11)) else {
        panic!("enforce must deny")
    };
    assert_eq!(
        (d.interceptor.as_str(), d.kind),
        ("budget", DenyKind::Policy)
    );
    assert_eq!(q.sink().records().len(), 1);
    assert_eq!(q.sink().records()[0].outcome, "deny");
    // `push` is enforce.
    let mut z = pipeline(&clock());
    z.push(budget()).unwrap();
    assert!(!z.evaluate(&llm(11)).is_allow());
}

#[test]
fn observed_refusal_charges_nothing() {
    let mut p = pipeline(&clock());
    p.push_with_mode(
        BudgetInterceptor::new([("c1".to_string(), 10)]),
        InterceptMode::Observe,
    )
    .unwrap();
    // 11 would be refused: proceeds but is not charged, so 10 still fits as
    // a clean (unobserved) allow.
    assert!(p.evaluate(&llm(11)).is_allow());
    assert!(p.evaluate(&llm(10)).is_allow());
    let kinds: Vec<_> = p.sink().records().iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        [
            "intercept.observed",
            "intercept.decision",
            "intercept.decision"
        ]
    );
}

#[test]
fn every_failure_mode_is_observable_and_enforceable() {
    for (fault, kind) in [
        (Fault::Deny, DenyKind::Policy),
        (Fault::Err, DenyKind::Error),
        (Fault::Panic, DenyKind::Panic),
        (Fault::Slow, DenyKind::Timeout),
        (Fault::CommitPanic, DenyKind::Panic),
    ] {
        let c = clock();
        let mut p = pipeline(&c);
        p.push_with_mode(refuser(fault, &c), InterceptMode::Observe)
            .unwrap();
        assert!(p.evaluate(&llm(1)).is_allow(), "{kind:?} observed");
        let r = p.sink().records();
        assert_eq!(r[0].kind, "intercept.observed");
        assert_eq!(r[0].deny_kind, Some(kind));
        assert_eq!(r[1].outcome, "allow");
        // The pipeline stays usable after an observed panic.
        assert!(p.evaluate(&llm(1)).is_allow());

        let c = clock();
        let mut e = pipeline(&c);
        e.push_with_mode(refuser(fault, &c), InterceptMode::Enforce)
            .unwrap();
        let Decision::Deny(d) = e.evaluate(&llm(1)) else {
            panic!("{kind:?} enforced must deny")
        };
        assert_eq!(d.kind, kind);
    }
}

#[test]
fn static_grants_cannot_be_observed() {
    let mut p = pipeline(&clock());
    let allow = AllowlistInterceptor::new([(
        "c1".to_string(),
        "mac".to_string(),
        Actions::Only(BTreeSet::from(["say".to_string()])),
    )]);
    let err = p.push_with_mode(allow, InterceptMode::Observe).unwrap_err();
    assert!(err.contains("cannot run in observe mode"), "{err}");
    // A custom interceptor is enforce-only unless it opts in.
    let c = clock();
    let mut custom = refuser(Fault::Deny, &c);
    custom.observable = false;
    assert!(p.push_with_mode(custom, InterceptMode::Observe).is_err());
    // Nothing was registered by the refused attempts.
    assert!(p.evaluate(&act("mac", "shell")).is_allow());
}

#[test]
fn observe_never_relaxes_another_interceptor_and_records_both() {
    let c = clock();
    let mut p = pipeline(&c);
    p.push_with_mode(refuser(Fault::Deny, &c), InterceptMode::Observe)
        .unwrap();
    p.push(AllowlistInterceptor::new([(
        "c1".to_string(),
        "mac".to_string(),
        Actions::Only(BTreeSet::from(["say".to_string()])),
    )]))
    .unwrap();
    // Allowed by the static grant: the observed refusal does not block.
    assert!(p.evaluate(&act("mac", "say")).is_allow());
    // Denied by the static grant: observed refusal is still audited first.
    let Decision::Deny(d) = p.evaluate(&act("mac", "shell")) else {
        panic!("static grant must still deny")
    };
    assert_eq!(d.interceptor, AllowlistInterceptor::NAME);
    let kinds: Vec<_> = p
        .sink()
        .records()
        .iter()
        .map(|r| (r.kind, r.outcome))
        .collect();
    assert_eq!(
        kinds,
        [
            ("intercept.observed", "would_deny"),
            ("intercept.decision", "allow"),
            ("intercept.observed", "would_deny"),
            ("intercept.decision", "deny"),
        ]
    );
    let seqs: Vec<_> = p.sink().records().iter().map(|r| r.seq).collect();
    assert_eq!(seqs, [0, 1, 2, 3]);
}

#[test]
fn unrecordable_observation_denies_instead_of_passing_silently() {
    let c = clock();
    // Room for the observation but not the decision.
    let mut p = Pipeline::with_parts(
        FlakySink {
            kept: Vec::new(),
            fail_from: 1,
        },
        c.clone(),
        50,
    );
    p.push_with_mode(refuser(Fault::Deny, &c), InterceptMode::Observe)
        .unwrap();
    let Decision::Deny(d) = p.evaluate(&llm(1)) else {
        panic!("unrecorded allow must deny")
    };
    assert_eq!(d.kind, DenyKind::Audit);
    // No room even for the observation.
    let mut q = Pipeline::with_parts(
        FlakySink {
            kept: Vec::new(),
            fail_from: 0,
        },
        c.clone(),
        50,
    );
    q.push_with_mode(refuser(Fault::Deny, &c), InterceptMode::Observe)
        .unwrap();
    let Decision::Deny(d) = q.evaluate(&llm(1)) else {
        panic!("unauditable observation must deny")
    };
    assert_eq!(d.kind, DenyKind::Audit);
}
