use coglet_fast_loop_work::mission::{BoardDecision, TaskBoard};
use serde_json::{Value, json};

fn board() -> TaskBoard {
    serde_json::from_value(json!({
        "steps": [
            {"id":"stock", "skill":"collect", "requirement":{"op":"at_least", "path":"/wood", "value":4}},
            {"id":"shelter", "skill":"build", "requirement":{"op":"equals", "path":"/shelter", "value":true}}
        ],
        "guards": [
            {"id":"danger", "when":{"op":"equals", "path":"/danger", "value":true}},
            {"id":"hungry", "when":{"op":"equals", "path":"/hungry", "value":true}}
        ]
    })).unwrap()
}
fn decision(board: &TaskBoard, state: &Value) -> String {
    match board.tick(state).decision {
        BoardDecision::Run(step) => format!("run:{}", step.id),
        BoardDecision::Interrupt(guard) => format!("stop:{}", guard.id),
        BoardDecision::Complete => "complete".into(),
    }
}

#[test]
fn live_state_reopens_steps_after_interrupt_and_restart() {
    let b = board();
    let mut world = json!({"wood":4, "shelter":false, "danger":false});
    assert_eq!(decision(&b, &world), "run:shelter");
    world["danger"] = json!(true);
    world["wood"] = json!(0); // Inventory changed while interrupted.
    let tick = b.tick(&world);
    assert_eq!(tick.met, vec![false, false]);
    assert_eq!(decision(&b, &world), "stop:danger");

    // Persist/reload the declarations, not a stale completion cursor.
    let b: TaskBoard = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    world["danger"] = json!(false);
    assert_eq!(decision(&b, &world), "run:stock");
    world["wood"] = json!(4);
    world["shelter"] = json!(true); // Another actor satisfied the next task.
    assert_eq!(decision(&b, &world), "complete");
    world["shelter"] = json!(false);
    assert_eq!(decision(&b, &world), "run:shelter");
}

#[test]
fn tick_guards_preempt_running_work_and_completion_in_declaration_order() {
    let b = board();
    let mut world = json!({"wood":0, "shelter":false, "danger":false, "hungry":false});
    assert_eq!(decision(&b, &world), "run:stock");
    world["danger"] = json!(true); // Next tick, without a skill completion.
    world["hungry"] = json!(true);
    assert_eq!(decision(&b, &world), "stop:danger");
    assert_eq!(decision(&b, &world), "stop:danger"); // No cooldown bypass.
    world["danger"] = json!(false);
    assert_eq!(decision(&b, &world), "stop:hungry");
    world["wood"] = json!(4);
    world["shelter"] = json!(true);
    assert_eq!(b.tick(&world).met, vec![true, true]);
    assert_eq!(decision(&b, &world), "stop:hungry"); // Guard wins even if done.
    world["hungry"] = json!(false);
    assert_eq!(decision(&b, &world), "complete");
}

#[test]
fn repeated_ticks_are_idempotent_and_skill_success_cannot_complete_a_requirement() {
    let b = board();
    let world = json!({"wood":3, "shelter":true, "skill_succeeded":true});
    let before = serde_json::to_value(&b).unwrap();
    for _ in 0..8 {
        assert_eq!(decision(&b, &world), "run:stock");
        assert_eq!(b.tick(&world).met, vec![false, true]);
    }
    assert_eq!(serde_json::to_value(&b).unwrap(), before);
}

#[test]
fn requirements_reject_missing_wrong_types_and_support_json_pointer_escaping() {
    let mut b = board();
    for world in [
        json!({}),
        json!({"wood":"4", "shelter":1}),
        json!({"wood":-1}),
    ] {
        assert_eq!(b.tick(&world).met, vec![false, false]);
    }
    b.steps[0].requirement = serde_json::from_value(json!({
        "op":"equals", "path":"/a~1b/~0flag", "value":null
    }))
    .unwrap();
    assert!(!b.tick(&json!({})).met[0]);
    assert!(b.tick(&json!({"a/b":{"~flag":null}})).met[0]);
    assert_eq!(
        TaskBoard::default().tick(&json!({})).decision,
        BoardDecision::Complete
    );
}
