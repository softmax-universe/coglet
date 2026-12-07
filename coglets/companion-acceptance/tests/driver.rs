use ciborium::Value;
use coglet_companion_acceptance::{CONFIG, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    deny: bool,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, raw: &[u8]) -> i32 {
        assert_eq!(op, Operation::Emit);
        if self.deny {
            return 2;
        }
        self.actions.push(ciborium::from_reader(raw).unwrap());
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, raw: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), raw.into());
        Ok(())
    }
}
fn memory(op: &str) -> Memory {
    let cfg = serde_json::json!({"profile":"adr0049-attended-v1", "coglet":format!("coglet:{}", "a".repeat(64)),
        "surface":format!("surface:{}", "b".repeat(64)), "operations":[op],
        "commands":{"acceptance test":{"capability":op,"args":{"target":"all"}}}});
    let mut m = Memory::default();
    m.files
        .insert(CONFIG.into(), serde_json::to_vec(&cfg).unwrap());
    m
}
fn event(kind: &str, seq: u64, phrase: &str) -> Event {
    Event {
        source: format!("surface:{}", "b".repeat(64)),
        kind: kind.into(),
        seq,
        logical_time: 1000 + seq,
        payload: BTreeMap::from([
            ("utterance".into(), Value::Text("c".repeat(32))),
            ("text".into(), Value::Text(phrase.into())),
        ]),
        correlation_id: "d".repeat(32),
    }
}
fn run(m: &mut Memory, step: u64, events: &[Event]) -> Result<(), HostError> {
    // Model the transactional host boundary: aborted staged writes are discarded.
    let mut stage = m.clone();
    wake(&mut Context::new(&mut stage, step, 1000, 9), events)?;
    *m = stage;
    Ok(())
}
#[test]
fn literal_final_emits_and_replay_cannot_repeat() {
    let mut m = memory("overlay.clear");
    run(
        &mut m,
        1,
        &[
            event("speech.start", 1, ""),
            event("speech.end", 2, "acceptance test"),
        ],
    )
    .unwrap();
    assert_eq!(m.actions.len(), 1);
    assert_eq!(m.actions[0].capability, "overlay.clear");
    run(&mut m, 2, &[event("speech.end", 3, "acceptance test")]).unwrap();
    assert_eq!(m.actions.len(), 1);
    assert_eq!(
        run(&mut m, 2, &[event("speech.end", 4, "acceptance test")]),
        Err(HostError::Conflict)
    );
}
#[test]
fn no_start_partial_unknown_phrase_or_foreign_source_never_act() {
    for phrase in [
        "acceptance test",
        "Acceptance test",
        "acceptance test ",
        "please acceptance test",
    ] {
        let mut m = memory("overlay.clear");
        run(&mut m, 1, &[event("speech.end", 1, phrase)]).unwrap();
        assert!(m.actions.is_empty());
        let mut m = memory("overlay.clear");
        run(
            &mut m,
            1,
            &[
                event("speech.start", 1, ""),
                event("speech.partial", 2, phrase),
            ],
        )
        .unwrap();
        assert!(m.actions.is_empty());
        if phrase != "acceptance test" {
            run(&mut m, 2, &[event("speech.end", 3, phrase)]).unwrap();
            assert!(m.actions.is_empty());
        }
    }
    let mut m = memory("overlay.clear");
    let mut e = event("speech.start", 1, "");
    e.source = format!("surface:{}", "e".repeat(64));
    run(&mut m, 1, &[e, event("speech.end", 2, "acceptance test")]).unwrap();
    assert!(m.actions.is_empty());
}
#[test]
fn missing_or_invalid_opt_in_denies() {
    let mut m = Memory::default();
    assert_eq!(run(&mut m, 1, &[]), Err(HostError::PermissionDenied));
    for op in ["llm.complete", "browser.eval", "manage.write", "mcp.*"] {
        let mut m = memory(op);
        assert_eq!(run(&mut m, 1, &[]), Err(HostError::InvalidArgument));
    }
}
#[test]
fn denial_propagates_without_persisting_or_retrying() {
    let mut m = memory("overlay.clear");
    m.deny = true;
    assert_eq!(
        run(
            &mut m,
            1,
            &[
                event("speech.start", 1, ""),
                event("speech.end", 2, "acceptance test")
            ]
        ),
        Err(HostError::PermissionDenied)
    );
    assert!(m.actions.is_empty());
    assert!(!m.files.contains_key("/data/acceptance-state.json"));
}
#[test]
fn all_companion_actions_reach_sdk_host_not_a_scripted_runtime() {
    for op in coglet_companion_acceptance::OPERATIONS {
        let mut m = memory(op);
        run(
            &mut m,
            1,
            &[
                event("speech.start", 1, ""),
                event("speech.end", 2, "acceptance test"),
            ],
        )
        .unwrap();
        assert_eq!(m.actions.len(), 1);
        assert_eq!(&m.actions[0].capability, op);
    }
}
#[test]
fn source_sequence_and_utterance_fences_survive_fresh_instances() {
    let mut m = memory("overlay.clear");
    run(&mut m, 1, &[event("speech.start", 5, "")]).unwrap();
    run(&mut m, 2, &[event("speech.end", 4, "acceptance test")]).unwrap();
    let mut e = event("speech.end", 6, "acceptance test");
    e.payload
        .insert("utterance".into(), Value::Text("e".repeat(32)));
    run(&mut m, 3, &[e]).unwrap();
    assert!(m.actions.is_empty());
    run(&mut m, 4, &[event("speech.end", 7, "acceptance test")]).unwrap();
    assert_eq!(m.actions.len(), 1);
}
