//! Coordinator/transport seam controls; MockEngine is not native Wasm proof.
use super::*;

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
    projected.apply_boundary_changes(&[change.clone()]).unwrap();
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
                runtime.apply_boundary_changes(&[change.clone()]).unwrap();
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
