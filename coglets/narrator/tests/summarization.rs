//! Opt-in asynchronous summarization: custody, trust and rollback over the real guest.
mod support;
use coglet_guest_rust::LlmRequest;
use coglet_memory::diary::{Batch, Diary, Policy, plan_compaction};
use coglet_narrator::{
    CURSOR, DIARY, TRACE, output_path,
    summarization::{LEDGER, summary_path},
};
use serde_json::{Value, json};
use support::*;

const REQUEST_ID: &str = "00000000000000000000000000000001";
const OTHER_ID: &str = "00000000000000000000000000000002";
const STRANGER: &str = "hub:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn start() -> Overlay {
    let mut h = Overlay::default();
    let a = inbox(&mut h, 0, completion("r0", 10));
    let b = inbox(&mut h, 1, summarize());
    run(&mut h, &[a, b]).unwrap();
    h
}
fn request(h: &Overlay, n: usize) -> LlmRequest {
    LlmRequest::from_cbor(&h.llm[n]).unwrap()
}
fn failure() -> Value {
    json!({"status":"failed","error":{"code":"unavailable","message":"gateway down","retryable":true}})
}
fn deliver(h: &mut Overlay, n: u64, sender: &str, request_id: &str, corr: &str, p: Value) -> bool {
    let event = reply(h, n, sender, request_id, corr, p);
    let before = h.files.get(LEDGER).cloned();
    run(h, &[event]).unwrap();
    h.files.get(LEDGER) != before.as_ref()
}

#[test]
fn summarization_stages_exact_sdk_prompt_once() {
    let mut h = start();
    let diary = Diary::parse(&h.files[DIARY]).unwrap();
    let batches: Vec<Batch> = compact()["batches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| Batch {
            run_id: b["run_id"].as_str().unwrap().into(),
            seq: b["seq"].as_u64().unwrap(),
            cost: b["cost"].as_u64().unwrap() as u32,
            text: b["text"].as_str().unwrap().into(),
        })
        .collect();
    let policy = Policy {
        runs_kept: 1,
        budget: 1,
        diary_lines: 50,
    };
    let plan = plan_compaction(&batches, "own", &diary, policy)
        .unwrap()
        .unwrap();
    assert_eq!(h.llm.len(), 1, "exactly one model request");
    let req = request(&h, 0);
    assert_eq!(req.id, REQUEST_ID);
    assert_eq!(req.correlation_id, REQUEST_ID);
    assert_eq!(req.capability, "llm.complete");
    assert_eq!(req.model, "narrator");
    assert_eq!(req.input.len(), 1);
    let prompt = match &req.input["prompt"] {
        coglet_types::Value::Text(t) => t.clone(),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(prompt, plan.prompt);
    let out: Value = serde_json::from_slice(&h.files[&output_path(1)]).unwrap();
    assert_eq!(out["kind"], "summarization_request");
    assert_eq!(out["destination"], summary_path(1));
    assert_eq!(out["cut"], 1);
    assert!(!h.files.contains_key(&summary_path(1)), "no result yet");
    // Redelivery of the same wake never stages again.
    let again = reply_free_wake(&mut h);
    run(&mut h, &[again]).unwrap();
    assert_eq!(h.llm.len(), 1);
}
fn reply_free_wake(h: &mut Overlay) -> coglet_guest_rust::Event {
    let (event, _) = frame(1, summarize());
    let _ = h;
    event
}

#[test]
fn summarization_pending_survives_restart_without_resend() {
    let mut h = start();
    let committed = h.files.clone();
    // Fresh guest instance, same files: replay both wakes and a later unrelated command.
    let again = [frame(0, completion("r0", 10)).0, frame(1, summarize()).0];
    run(&mut h, &again).unwrap();
    assert_eq!(h.files, committed);
    assert_eq!(h.llm.len(), 1);
    let later = inbox(&mut h, 2, completion("r1", 11));
    run(&mut h, &[later]).unwrap();
    assert_eq!(h.llm.len(), 1, "later wakes never resend a pending request");
    assert!(h.files.contains_key(LEDGER));
    // The reply still completes the pending request after the restarts.
    assert!(deliver(
        &mut h,
        3,
        GATEWAY,
        REQUEST_ID,
        REQUEST_ID,
        summary_ok("I built a red moon.")
    ));
    let done: Value = serde_json::from_slice(&h.files[&summary_path(1)]).unwrap();
    assert_eq!(done["kind"], "summary");
    assert_eq!(done["text"], "I built a red moon.");
    assert_eq!(done["cut"], 1);
    assert_eq!(h.llm.len(), 1);
}

#[test]
fn summarization_reply_requires_sender_request_and_correlation() {
    let mut h = start();
    let ok = summary_ok("forged");
    assert!(!deliver(
        &mut h,
        2,
        STRANGER,
        REQUEST_ID,
        REQUEST_ID,
        ok.clone()
    ));
    assert!(!deliver(
        &mut h,
        3,
        SOURCE,
        REQUEST_ID,
        REQUEST_ID,
        ok.clone()
    ));
    assert!(!deliver(
        &mut h,
        4,
        GATEWAY,
        OTHER_ID,
        REQUEST_ID,
        ok.clone()
    ));
    assert!(!deliver(&mut h, 5, GATEWAY, REQUEST_ID, OTHER_ID, ok));
    assert!(!h.files.contains_key(&summary_path(1)));
    // Oversize output is rejected terminally, not truncated.
    let big = summary_ok(&"x".repeat(16 * 1024 + 1));
    assert!(deliver(&mut h, 6, GATEWAY, REQUEST_ID, REQUEST_ID, big));
    let done: Value = serde_json::from_slice(&h.files[&summary_path(1)]).unwrap();
    assert_eq!(done["kind"], "summary_failed");
    assert_eq!(done["reason"], "rejected");
}

#[test]
fn summarization_failure_is_terminal_without_retry() {
    let mut h = start();
    assert!(deliver(
        &mut h,
        2,
        GATEWAY,
        REQUEST_ID,
        REQUEST_ID,
        failure()
    ));
    let done: Value = serde_json::from_slice(&h.files[&summary_path(1)]).unwrap();
    assert_eq!(done["kind"], "summary_failed");
    assert_eq!(done["reason"], "failed");
    let frozen = h.files.clone();
    // A late success or duplicate cannot revive it, and nothing is ever resent.
    assert!(!deliver(
        &mut h,
        3,
        GATEWAY,
        REQUEST_ID,
        REQUEST_ID,
        summary_ok("late")
    ));
    assert_eq!(frozen[&summary_path(1)], h.files[&summary_path(1)]);
    assert_eq!(h.llm.len(), 1);
    // A host refusal stages nothing and is terminal too.
    let mut refused = Overlay {
        llm_result: 2,
        ..Overlay::default()
    };
    let a = inbox(&mut refused, 0, completion("r0", 10));
    let b = inbox(&mut refused, 1, summarize());
    run(&mut refused, &[a, b]).unwrap();
    assert!(refused.llm.is_empty());
    let done: Value = serde_json::from_slice(&refused.files[&summary_path(1)]).unwrap();
    assert_eq!(done["reason"], "refused");
    refused.llm_result = 0;
    let c = inbox(&mut refused, 2, completion("r1", 11));
    run(&mut refused, &[c]).unwrap();
    assert!(refused.llm.is_empty(), "never retried");
}

#[test]
fn summarization_no_cut_stages_no_request() {
    let mut h = Overlay::default();
    let mut command = summarize();
    command["runs_kept"] = json!(5);
    command["budget"] = json!(u64::MAX);
    let a = inbox(&mut h, 0, command);
    run(&mut h, &[a]).unwrap();
    assert!(h.llm.is_empty());
    assert!(!h.files.contains_key(LEDGER));
    let out: Value = serde_json::from_slice(&h.files[&output_path(0)]).unwrap();
    assert_eq!(out["kind"], "no_compaction");
    assert!(!h.files.contains_key(&summary_path(0)));
}

#[test]
fn summarization_invalid_batch_rolls_back_state_and_effects() {
    let mut h = Overlay::default();
    let a = inbox(&mut h, 0, completion("r0", 10));
    let b = inbox(&mut h, 1, summarize());
    let c = inbox(&mut h, 2, json!({"op":"unknown"}));
    let before = h.files.clone();
    assert!(run(&mut h, &[a.clone(), b.clone(), c]).is_err());
    assert_eq!((&before, h.llm.len()), (&h.files, 0));
    // A write failure after the request was staged discards the request and the ledger.
    h.fail = Some(CURSOR.into());
    assert!(run(&mut h, &[a.clone(), b.clone()]).is_err());
    assert_eq!((&before, h.llm.len()), (&h.files, 0));
    for path in [LEDGER, TRACE, DIARY] {
        assert!(!h.files.contains_key(path));
    }
    // Untrusted configuration (bad sender / non-hex id) is refused before any effect.
    let mut h = Overlay::default();
    let a = inbox(&mut h, 0, completion("r0", 10));
    let mut bad = summarize();
    bad["llm_sender"] = json!("hub:short");
    let (a, b) = (a, inbox(&mut h, 1, bad));
    let before = h.files.clone();
    assert!(run(&mut h, &[a, b]).is_err());
    assert_eq!((&before, h.llm.len()), (&h.files, 0));
}
