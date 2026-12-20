//! Coordinator/transport seam controls; MockEngine is not native Wasm proof.
use super::*;
use crate::SurfaceSession;

#[test]
fn original_work_barrier_skips_retired_publications_without_blocking_unrelated_dispatch() {
    let mut f = Fixture::new();
    f.service.retire_unentered_work(f.binding.clone()).unwrap();
    f.service.managed_start().unwrap();
    let owner = f.setup["manifest"]["id"].as_str().unwrap();
    let surface = format!("surface:{}", "b".repeat(64));
    let mut session = SurfaceSession::new(
        crate::SurfaceBinding::new(surface.clone(), vec![owner.into()]).unwrap(),
    );
    for frame in [
        json!({"type":"hello","body":{"surface":surface,"offer":{"versions":["0.1"]},"clock":100,"correlation_id":"1".repeat(32)}}),
        json!({"type":"capabilities","body":{"revision":1,"clock":100,"entries":[
            {"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{}},
            {"name":"speech.work","events":[],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{"speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}
        ],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_result"],"resources":["audio.mic","audio.speaker"],"expires":1000000}],"correlation_id":"3".repeat(32)}}),
    ] {
        assert_eq!(session.send(&cbor(&frame).unwrap(), 100), 0);
    }
    for (i, capability, args) in [
        (
            4,
            "intent.complete",
            json!({"request":f.binding.request["request"]}),
        ),
        (
            5,
            "speech.work_result",
            json!({"turn":f.binding.request["turn"],"call":f.binding.request["call"],"epoch":16,"status":"succeeded","value":{}}),
        ),
        (
            6,
            "speech.work_result",
            json!({"turn":"7".repeat(32),"call":"8".repeat(32),"epoch":16,"status":"succeeded","value":{}}),
        ),
    ] {
        let id = format!("{i:032x}");
        let action = json!({"id":id,"coglet":owner,"capability":capability,"args":args,"deadline":10000,"correlation_id":id});
        f.service
            .state
            .runtime
            .pending_actions
            .insert(id.clone(), action);
        f.service
            .state
            .runtime
            .ledger
            .get_mut("actions")
            .unwrap()
            .insert(id.clone());
        f.service.state.dispatch_order.push(id);
    }
    let before = std::fs::read(f.dir.path().join("state.wal")).unwrap();
    for i in [4, 5] {
        assert!(
            f.service
                .prepare_dispatch(&session, &format!("{i:032x}"), 100)
                .unwrap_err()
                .contains("publication retired")
        );
    }
    assert_eq!(
        before,
        std::fs::read(f.dir.path().join("state.wal")).unwrap()
    );
    let (id, bytes) = f
        .service
        .next_dispatch(&session, &Default::default(), 100)
        .unwrap()
        .unwrap();
    assert_eq!(id, format!("{:032x}", 6));
    assert!(!bytes.is_empty());
    assert_eq!(f.service.state.dispatches.len(), 1);
    assert!(f.service.state.router.is_empty());
}

fn inbox_change(f: &Fixture, request: &str) -> Value {
    let mut event = f.event();
    event["payload"]["request"] = json!(request);
    let message = json!({"id":"8".repeat(32),"index":0,"sender":event["source"],"event":event});
    json!({"audit_id":"9".repeat(32),"method":"hub.inbox","target":f.setup["manifest"]["id"],
        "actor":format!("hub:{}","a".repeat(64)),"ticket":null,"path":"/data/inbox.jsonl","before":null,
        "after":hex::encode(format!("{}\n",serde_json::to_string(&message).unwrap()))})
}

#[test]
fn original_work_barrier_checks_combined_staged_inputs_once_and_unrelated_work_runs() {
    let mut f = Fixture::new();
    f.service.retire_unentered_work(f.binding.clone()).unwrap();
    f.service.managed_start().unwrap();
    let change = inbox_change(&f, &"7".repeat(32));
    let mut projected = f.service.state.runtime.clone();
    projected
        .apply_boundary_changes(std::slice::from_ref(&change))
        .unwrap();
    f.service.state.staged_boundary = Some(StagedBoundary {
        runtime: projected,
        changes: vec![change],
    });
    f.service
        .enqueue(f.setup["inputs"]["events"][0].clone())
        .unwrap();
    // begin_attempt merges the staged change. Starting from staged.runtime
    // again at final entry would fail the immutable boundary.before check.
    let (inputs, _, _) = f
        .service
        .begin_attempt(&f.setup["inputs"])
        .unwrap()
        .unwrap();
    RuntimeService::check_work_inputs(
        &f.service.state,
        inputs["events"].as_array().unwrap(),
        &inputs,
    )
    .unwrap();
    let result = f
        .service
        .run_next(
            &f.setup["inputs"],
            &mut MockEngine::new(f.setup["guest_script"].clone()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(f.service.store.records().len(), 1);
    assert!(f.service.work_retirement_receipt(&"1".repeat(32)).is_ok());
}

#[test]
fn original_work_barrier_refuses_queued_or_prospective_inbox_before_engine_entry() {
    for mode in ["queued", "prospective", "staged"] {
        let mut f = Fixture::new();
        f.service.retire_unentered_work(f.binding.clone()).unwrap();
        f.service.managed_start().unwrap();
        let mut context = f.setup["inputs"].clone();
        let change = inbox_change(&f, &"1".repeat(32));
        match mode {
            "queued" => {
                f.service.state.router.enqueue(f.event()).unwrap();
            }
            "prospective" => {
                context["boundary"] = json!([change]);
                f.service
                    .enqueue(f.setup["inputs"]["events"][0].clone())
                    .unwrap();
            }
            "staged" => {
                let mut runtime = f.service.state.runtime.clone();
                runtime
                    .apply_boundary_changes(std::slice::from_ref(&change))
                    .unwrap();
                f.service.state.staged_boundary = Some(StagedBoundary {
                    runtime,
                    changes: vec![change],
                });
                f.service
                    .enqueue(f.setup["inputs"]["events"][0].clone())
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let before = std::fs::read(f.dir.path().join("state.wal")).unwrap();
        let err = f
            .service
            .run_next(&context, &mut MockEngine::new(json!([])))
            .unwrap_err();
        assert!(err.contains("administratively retired"), "{mode}: {err}");
        assert!(f.service.store.records().is_empty());
        assert!(f.service.state.runtime.unresolved_attempt.is_none());
        assert_eq!(
            std::fs::read(f.dir.path().join("state.wal")).unwrap(),
            before
        );
    }
}
