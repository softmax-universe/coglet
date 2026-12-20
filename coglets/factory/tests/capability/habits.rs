use super::*;
use coglet_factory::capability::{HabitDecision, HabitRequest, SkillPatch};
use std::time::Instant;

fn cluster() -> serde_json::Value {
    json!({
        "request_kind": "inspect",
        "state_predicates": [{"pointer":"/ready","equals":{"source":"literal","value":true}}],
        "episodes": (["north", "south", "east"].iter().enumerate().map(|(i, site)| json!({
            "id":format!("episode-{i}"), "fast_abstained":true,
            "request":{"kind":"inspect","params":{"site":site}},
            "initial_state":{"ready":true,"at":"home","sampled":"none"},
            "actions":[
                {"invocation":{"primitive":"navigate","args":{"point":site}},
                 "expected":{"predicate":"Equals","pointer":"/at","value":site},
                 "after":{"ready":true,"at":site,"sampled":"none"}},
                {"invocation":{"primitive":"sample","args":{"point":site,"count":2}},
                 "expected":{"predicate":"Equals","pointer":"/sampled","value":site},
                 "after":{"ready":true,"at":site,"sampled":site}}
            ]
        })).collect::<Vec<_>>())
    })
}
fn habit_command(data: serde_json::Value) -> Event {
    event("factory.ticket", 1, [("capability", Value::Text(json!({
        "ticket":TICKET, "skill_name":"inspection-habit", "goal":"Inspect requested site",
        "expires_at":100, "fulfilled_cluster":data
    }).to_string()))])
}
pub(super) fn install(h: &mut TestHost) -> coglet_factory::capability::SkillHabit {
    configure(h);
    let command = habit_command(cluster());
    let wake = inbox(h, command, 1);
    h.run(wake.clone());
    h.run(wake); // Admission retries cannot compile twice or stage a model call.
    assert!(h.staged.is_empty());
    assert!(h.timers.is_empty());
    assert_eq!(h.count("outbox"), 0);
    let key = h.logs.last().unwrap().fields["proposal_id"]
        .as_text()
        .unwrap()
        .to_owned();
    assert!(
        Repository::new(h)
            .retained_skill_recipe(&key)
            .unwrap()
            .is_none()
    );
    let Some(SkillPatch::Habit(habit)) = Repository::new(h).retained_skill_patch(&key).unwrap()
    else {
        panic!("habit missing")
    };
    assert_eq!(habit.kind, "habit");
    habit
}
pub(super) fn request() -> HabitRequest {
    serde_json::from_value(json!({"kind":"inspect","params":{"site":"west"}})).unwrap()
}

#[test]
fn three_fulfilled_episodes_crystallize_and_execute_new_instance_with_zero_llm() {
    let mut h = TestHost::new();
    let habit = install(&mut h);
    let state = json!({"ready":true,"at":"home","sampled":"none"});
    let request = request();
    let start = Instant::now();
    let mut run = habit.decide(&request, &state, &[]).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed.as_millis() < 10, "bounded decide took {elapsed:?}");
    let HabitDecision::Act(first) = run
        .advance_with_telemetry(&mut Context::new(&mut h, 1, 1, 3), &state, &[], 1)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(first.kind, "navigate");
    assert_eq!(first.args["point"], "west");
    let after = json!({"ready":true,"at":"west","sampled":"none"});
    // Cursor persists across a normal embedding checkpoint.
    let mut run: coglet_factory::capability::HabitRun =
        serde_json::from_value(serde_json::to_value(run).unwrap()).unwrap();
    let HabitDecision::Act(second) = run
        .advance_with_telemetry(&mut Context::new(&mut h, 2, 2, 3), &after, &[], 2)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(second.kind, "sample");
    assert_eq!(second.args["point"], "west");
    assert_eq!(second.args["count"], 2);
    assert_eq!(
        run.advance(&json!({"ready":true,"at":"west","sampled":"west"}), &[], 3),
        HabitDecision::Fulfilled
    );
    let final_state = json!({"ready":true,"at":"west","sampled":"west"});
    for tick in 4..6 {
        assert_eq!(
            run.advance_with_telemetry(
                &mut Context::new(&mut h, tick, tick, 3),
                &final_state,
                &[],
                tick,
            )
            .unwrap(),
            HabitDecision::Fulfilled,
        );
    }
    let metrics: Vec<_> = h
        .logs
        .iter()
        .filter(|entry| entry.message == "factory.habit.execute")
        .collect();
    assert_eq!(metrics.len(), 2);
    assert_eq!(metrics[0].fields["habit_hit"], Value::Bool(true));
    assert_eq!(metrics[1].fields["habit_hit"], Value::Bool(false));
    for entry in metrics {
        assert_eq!(
            entry.fields["skill_id"],
            Value::Text(habit.skill_id.clone())
        );
        assert_eq!(entry.fields["steps_executed"], Value::Integer(1.into()));
        assert_eq!(entry.fields["llm_calls_avoided"], Value::Integer(1.into()));
    }
    assert!(h.staged.is_empty());
}

#[test]
fn catalog_routes_only_abstention_and_surprise_to_slow_planner() {
    use std::cell::Cell;
    let mut h = TestHost::new();
    let habit = install(&mut h);
    let catalog = coglet_factory::catalog::HabitCatalog {
        habits: vec![habit.clone()],
    };
    let calls = Cell::new(0);
    let plan = || {
        calls.set(calls.get() + 1);
        "slow"
    };
    let request = request();
    let state = json!({"ready":true});
    let mut run = catalog.decide(&request, &state, &[], plan).unwrap();
    assert_eq!(calls.get(), 0);
    assert!(matches!(
        run.advance_or_plan(&state, &[], 1, |_| {
            calls.set(calls.get() + 1);
            "slow"
        }),
        Ok(HabitDecision::Act(_))
    ));
    assert_eq!(calls.get(), 0);
    assert_eq!(
        run.advance_or_plan(&state, &[], 2, |surprise| {
            assert!(surprise.is_some());
            calls.set(calls.get() + 1);
            "replan"
        }),
        Err("replan")
    );
    assert_eq!(calls.get(), 1);
    assert!(
        catalog
            .decide(&request, &json!({"ready":false}), &[], plan)
            .is_err()
    );
    assert_eq!(calls.get(), 2);
    assert!(
        catalog
            .decide(
                &request,
                &state,
                std::slice::from_ref(&habit.skill_id),
                plan
            )
            .is_err()
    );
    assert_eq!(calls.get(), 3);
    let ambiguous = coglet_factory::catalog::HabitCatalog {
        habits: vec![habit.clone(), habit],
    };
    assert!(ambiguous.decide(&request, &state, &[], plan).is_err());
    assert_eq!(calls.get(), 4);
    assert!(h.staged.is_empty());
}

#[test]
fn habit_predicate_request_and_set_aside_abstentions_route_to_planner() {
    let mut h = TestHost::new();
    let habit = install(&mut h);
    let request = request();
    assert!(
        habit
            .decide(&request, &json!({"ready":false}), &[])
            .is_none()
    );
    assert!(habit.decide(&request, &json!({}), &[]).is_none());
    let state = json!({"ready":true});
    let disabled = vec![habit.skill_id.clone()];
    assert!(habit.decide(&request, &state, &disabled).is_none());
    for invalid in [
        json!({"kind":"other","params":{"site":"west"}}),
        json!({"kind":"inspect","params":{"site":4}}),
        json!({"kind":"inspect","params":{}}),
    ] {
        let invalid = serde_json::from_value(invalid).unwrap();
        assert!(habit.decide(&invalid, &state, &[]).is_none());
    }
    let mut run = habit.decide(&request, &state, &[]).unwrap();
    assert!(matches!(
        run.advance(&state, &disabled, 1),
        HabitDecision::SlowPlanner { surprise: None }
    ));
    let mut run = habit.decide(&request, &state, &[]).unwrap();
    assert!(matches!(
        run.advance(&json!({"ready":false}), &[], 1),
        HabitDecision::SlowPlanner { surprise: None }
    ));
    let mut run = habit.decide(&request, &state, &[]).unwrap();
    assert!(matches!(run.advance(&state, &[], 1), HabitDecision::Act(_)));
    assert!(matches!(
        run.advance(&json!({"ready":true,"at":"west"}), &disabled, 2),
        HabitDecision::SlowPlanner { surprise: None }
    ));
    assert!(h.staged.is_empty());
}

#[test]
fn habit_surprise_verifies_each_step_and_final_result_before_completion() {
    let mut h = TestHost::new();
    let habit = install(&mut h);
    let state = json!({"ready":true});
    let request = request();
    for fail_final in [false, true] {
        let mut run = habit.decide(&request, &state, &[]).unwrap();
        assert!(matches!(run.advance(&state, &[], 1), HabitDecision::Act(_)));
        if fail_final {
            assert!(matches!(
                run.advance(&json!({"ready":true,"at":"west"}), &[], 2),
                HabitDecision::Act(_)
            ));
        }
        let decision = run.advance(&json!({"at":"blocked","sampled":"none"}), &[], 3);
        let HabitDecision::SlowPlanner {
            surprise: Some(surprise),
        } = decision
        else {
            panic!("missing Surprise")
        };
        assert_eq!(surprise.action.unwrap().rule, habit.skill_id);
        assert_eq!(surprise.tick, 3);
        assert!(matches!(
            run.advance(&state, &[], 4),
            HabitDecision::SlowPlanner { surprise: None }
        ));
    }
}

#[test]
fn habit_compiler_rejects_unconfirmed_duplicate_ungrounded_and_single_scene_clusters() {
    for mutation in 0..10 {
        let mut h = TestHost::new();
        configure(&mut h);
        let mut data = cluster();
        match mutation {
            0 => {
                data["episodes"].as_array_mut().unwrap().pop();
            }
            1 => data["episodes"][1]["id"] = data["episodes"][0]["id"].clone(),
            2 => data["episodes"][0]["fast_abstained"] = json!(false),
            3 => data["episodes"][0]["actions"][0]["after"]["at"] = json!("wrong"),
            4 => data["episodes"][0]["actions"][0]["invocation"]["primitive"] = json!("invented"),
            5 => data["episodes"][0]["initial_state"]["ready"] = json!(false),
            6 => data["episodes"][0]["actions"][0]
                .as_object_mut()
                .unwrap()
                .remove("expected")
                .map(|_| ())
                .unwrap(),
            7 => {
                for episode in data["episodes"].as_array_mut().unwrap() {
                    for action in episode["actions"].as_array_mut().unwrap() {
                        action["invocation"]["args"]["point"] = json!("fixed");
                    }
                }
            }
            8 => {
                data["episodes"][0]["actions"][0]["invocation"]["args"]["point"] =
                    json!("unexplained")
            }
            _ => {
                // Both ExpectedResults still verify, but the second action
                // would abstain on the applicability predicate during replay.
                for episode in data["episodes"].as_array_mut().unwrap() {
                    episode["actions"][0]["after"]["ready"] = json!(false);
                }
            }
        }
        let wake = inbox(&mut h, habit_command(data), 1);
        assert!(
            h.run_failure(wake, false).is_err(),
            "mutation {mutation} accepted"
        );
        assert!(h.staged.is_empty());
    }
}
