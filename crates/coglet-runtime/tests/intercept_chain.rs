//! Hash-chained audit trail over the intercept pipeline.
use coglet_runtime::intercept::*;
use coglet_runtime::intercept_chain::*;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct FakeClock(AtomicU64);
impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Observable interceptor that refuses every call.
struct Refuser;
impl Interceptor for Refuser {
    fn name(&self) -> &str {
        "refuser"
    }
    fn applies(&self, _: Boundary) -> bool {
        true
    }
    fn check(&self, _: &Call, _: &Deadline) -> Result<Verdict, String> {
        Ok(Verdict::Deny("nope".into()))
    }
    fn observable(&self) -> bool {
        true
    }
}

struct DownSink;
impl TraceSink for DownSink {
    fn record(&mut self, _: TraceRecord) -> Result<(), String> {
        Err("sink down".into())
    }
}

fn pipeline<S: TraceSink>(sink: S) -> Pipeline<S> {
    Pipeline::with_parts(sink, Arc::new(FakeClock(AtomicU64::new(0))), 50)
}

/// observe-then-enforce: the same refusal is audited as would_deny, then blocks.
fn run_sequence() -> ChainedTrace<MemoryTrace> {
    let call = Call::llm_complete("c1", "m", 5, &json!({"p": 1}));
    let mut observing = pipeline(ChainedTrace::new(MemoryTrace::new(16)));
    observing
        .push_with_mode(Refuser, InterceptMode::Observe)
        .unwrap();
    assert!(observing.evaluate(&call).is_allow());
    let observed = observing.sink().entries().to_vec();

    let mut enforcing = pipeline(ChainedTrace::new(MemoryTrace::new(16)));
    enforcing.push(Refuser).unwrap();
    assert!(!enforcing.evaluate(&call).is_allow());
    assert!(!enforcing.evaluate(&call).is_allow());
    assert_eq!(observed.len(), 2);
    assert_eq!(enforcing.sink().entries().len(), 2);

    // Build one chain over the whole observe-then-enforce history.
    let mut chain = ChainedTrace::new(MemoryTrace::new(16));
    for (r, _) in observed.iter().chain(enforcing.sink().entries().iter()) {
        chain.record(r.clone()).unwrap();
    }
    chain
}

#[test]
fn observe_then_enforce_chain_verifies_and_head_is_deterministic() {
    let a = run_sequence();
    let b = run_sequence();
    assert_eq!(a.entries().len(), 4);
    assert_eq!(a.entries()[0].0.kind, "intercept.observed");
    assert_eq!(a.entries()[3].0.outcome, "deny");
    assert_eq!(verify_chain(a.entries()), Ok(()));
    assert_eq!(a.verify(), Ok(()));
    assert_eq!(a.head(), b.head());
    assert_ne!(a.head(), genesis_hash());
    assert_eq!(a.head(), a.entries().last().unwrap().1);
    // Inner sink saw exactly the same records.
    assert_eq!(a.inner().records().len(), 4);
    assert_eq!(
        ChainedTrace::new(MemoryTrace::new(1)).head(),
        genesis_hash()
    );
    assert_eq!(genesis_hash(), "0".repeat(64));
}

#[test]
fn chain_does_not_change_record_shape() {
    let call = Call::llm_complete("c1", "m", 5, &json!({"p": 1}));
    let mut plain = pipeline(MemoryTrace::new(4));
    let mut chained = pipeline(ChainedTrace::new(MemoryTrace::new(4)));
    plain.push(Refuser).unwrap();
    chained.push(Refuser).unwrap();
    plain.evaluate(&call);
    chained.evaluate(&call);
    assert_eq!(
        plain.sink().records()[0].to_value(),
        chained.sink().inner().records()[0].to_value()
    );
}

#[test]
fn modified_dropped_and_swapped_records_fail_at_the_right_index() {
    let chain = run_sequence();
    let good = chain.entries().to_vec();

    // Modified field in record 2 fails at 2 (its own hash no longer matches).
    let mut modified = good.clone();
    modified[2].0.units += 1;
    assert_eq!(verify_chain(&modified), Err(ChainError { index: 2 }));

    // Deleting record 1 fails at 1 (record 2 no longer follows genesis chain).
    let mut dropped = good.clone();
    dropped.remove(1);
    assert_eq!(verify_chain(&dropped), Err(ChainError { index: 1 }));

    // Swapping 1 and 2 fails at 1.
    let mut swapped = good.clone();
    swapped.swap(1, 2);
    assert_eq!(verify_chain(&swapped), Err(ChainError { index: 1 }));

    // Dropping the first record fails at 0.
    let mut head_dropped = good.clone();
    head_dropped.remove(0);
    assert_eq!(verify_chain(&head_dropped), Err(ChainError { index: 0 }));

    // Tampered stored hash fails at that record.
    let mut forged = good.clone();
    forged[3].1 = "f".repeat(64);
    assert_eq!(verify_chain(&forged), Err(ChainError { index: 3 }));

    // Prefix is still a valid chain (tail truncation needs the external head).
    assert_eq!(verify_chain(&good[..2]), Ok(()));
    assert_eq!(verify_chain(&[]), Ok(()));
}

#[test]
fn failing_inner_sink_denies_with_audit_and_does_not_advance_head() {
    let mut p = pipeline(ChainedTrace::new(DownSink));
    p.push(BudgetInterceptor::new([("c1".to_string(), 100)]))
        .unwrap();
    let call = Call::llm_complete("c1", "m", 5, &json!({}));
    match p.evaluate(&call) {
        Decision::Deny(d) => assert_eq!(d.kind, DenyKind::Audit),
        Decision::Allow => panic!("unrecordable audit must deny"),
    }
    assert_eq!(p.sink().head(), genesis_hash());
    assert!(p.sink().entries().is_empty());
}
