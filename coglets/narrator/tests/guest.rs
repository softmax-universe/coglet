mod support;
use coglet_memory::diary::{Diary, TRANSCRIPT_WINS_RULE, Trace};
use coglet_narrator::{CURSOR, DIARY, TRACE, output_path};
use serde_json::{Value, json};
use support::*;

#[test]
fn run_completion_appends_once_after_restart() {
    let mut h = Overlay::default();
    let event = inbox(&mut h, 0, completion("r0", 10));
    run(&mut h, std::slice::from_ref(&event)).unwrap();
    let committed = h.files.clone();
    run(&mut h, &[event]).unwrap();
    assert_eq!(committed, h.files);
    assert_eq!(Diary::parse(&h.files[DIARY]).unwrap().len(), 1);
}
#[test]
fn compaction_keeps_entire_newest_run_and_transcript_precedence() {
    let mut h = Overlay::default();
    let a = inbox(&mut h, 0, completion("r0", 10));
    let b = inbox(&mut h, 1, compact());
    run(&mut h, &[a, b]).unwrap();
    let output: Value = serde_json::from_slice(&h.files[&output_path(1)]).unwrap();
    assert_eq!(output["cut"], 1);
    assert_eq!(output["summarized_runs"], json!(["old"]));
    let prompt = output["prompt"].as_str().unwrap();
    assert!(prompt.contains(TRANSCRIPT_WINS_RULE));
    assert!(prompt.contains("I built a red moon (not blue)."));
    assert!(prompt.contains("built synthetic blue moon"));
    assert!(!prompt.contains("newest batch"));
}
#[test]
fn session_start_records_exact_diary_injection_boundary() {
    let mut h = Overlay::default();
    let a = inbox(&mut h, 0, completion("r0", 10));
    let b = inbox(&mut h, 1, completion("r1", 11));
    let c = inbox(&mut h, 2, json!({"op":"session_start","lines":1}));
    run(&mut h, &[a, b, c]).unwrap();
    let diary = Diary::parse(&h.files[DIARY]).unwrap();
    let trace = Trace::thaw(&h.files[TRACE]).unwrap();
    let output: Value = serde_json::from_slice(&h.files[&output_path(2)]).unwrap();
    assert_eq!(output["diary"]["first"], 1);
    assert_eq!(output["diary"]["count"], 1);
    assert_eq!(output["diary"]["head_digest"], diary.entries()[1].digest);
    assert_eq!(trace.records().len(), 1);
    assert!(output["text"].as_str().unwrap().contains("r1"));
    assert!(!output["text"].as_str().unwrap().contains("r0"));
}
#[test]
fn later_diary_growth_does_not_change_frozen_compaction_input() {
    let mut h = Overlay::default();
    let a = inbox(&mut h, 0, completion("r0", 10));
    let b = inbox(&mut h, 1, compact());
    run(&mut h, &[a, b.clone()]).unwrap();
    let frozen = h.files[&output_path(1)].clone();
    let old_trace = h.files[TRACE].clone();
    let c = inbox(&mut h, 2, completion("r1", 11));
    run(&mut h, &[c]).unwrap();
    run(&mut h, &[b]).unwrap();
    assert_eq!(frozen, h.files[&output_path(1)]);
    assert_eq!(old_trace, h.files[TRACE]);
}
#[test]
fn invalid_batch_rolls_back_diary_trace_cursor_and_output() {
    let mut h = Overlay::default();
    let first = inbox(&mut h, 0, completion("r0", 10));
    run(&mut h, &[first]).unwrap();
    let a = inbox(&mut h, 1, completion("r1", 11));
    let b = inbox(&mut h, 2, json!({"op":"session_start","lines":50}));
    let c = inbox(&mut h, 3, json!({"op":"unknown"}));
    let before = h.files.clone();
    assert!(run(&mut h, &[a.clone(), b.clone(), c]).is_err());
    assert_eq!(before, h.files);
    h.fail = Some(CURSOR.into());
    assert!(run(&mut h, &[a, b]).is_err());
    assert_eq!(before, h.files);
    h.fail = None;
    assert_eq!(h.files[TRACE], before[TRACE]);
}
