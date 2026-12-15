use coglet_cli::dev_surface::{Session, serve};
use serde_json::{Value, json};
use std::io::Cursor;

fn fixture() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "llm")
        .unwrap()["steps"][0]["send"]
        .clone();
    // Explicit mock stuck case: thinking issues a request but never changes
    // world state or receives a provider reply. No fabricated provider output.
    setup["guest_script"]["calls"][0]["argument"]["input"] =
        json!({"prompt":"PRIVATE stuck at blocked gate"});
    setup
}
fn rpc(session: &mut Session, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut input = Vec::new();
    for (i, (name, args)) in calls.iter().enumerate() {
        let request = json!({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}});
        serde_json::to_writer(&mut input, &request).unwrap();
        input.push(b'\n');
    }
    let mut out = Vec::new();
    serve(Cursor::new(input), &mut out, session).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| {
            let response: Value = serde_json::from_str(line).unwrap();
            assert_eq!(response["result"]["isError"], false, "{response}");
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap()
        })
        .collect()
}
#[test]
fn agent_reproduces_mock_stuck_case_using_only_three_mcp_tools_and_replay_rows_equal() {
    let mut session = Session::new(fixture(), true).unwrap();
    let out = rpc(
        &mut session,
        &[
            ("load", json!({})),
            ("force_think", json!({})),
            ("force_think", json!({})),
            ("read_ai_log", json!({})),
            ("load", json!({"replay":true})),
            ("read_ai_log", json!({})),
        ],
    );
    assert_eq!(out[1]["status"], "committed");
    assert_eq!(
        out[1]["state_hash"], out[2]["state_hash"],
        "recorded stuck world did not move"
    );
    assert_eq!(out[3], out[5]);
    assert_eq!(out[3]["rows"].as_array().unwrap().len(), 2);
    assert!(!out[3].to_string().contains("PRIVATE"));
    assert_eq!(session.control_journal().len(), 6);
    assert!(session.control_journal().iter().all(|r| r["dev"] == true));
    assert!(
        session.trace().unwrap()["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["events"][0]["kind"] == "dev.force_think")
    );
}
#[test]
fn refuses_without_dev_grant_and_never_infers_it_from_fixture() {
    let mut setup = fixture();
    setup["dev_grant"] = json!(true);
    assert!(Session::new(setup, false).is_err());
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args(["dev-mcp", "--fixture", "/nonexistent"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains("dev grant required")
    );
}
#[test]
fn query_bounds_pagination_reset_and_failed_commands_preserve_head() {
    let mut session = Session::new(fixture(), true).unwrap();
    assert!(session.call("force_think", json!({})).is_err());
    session.call("load", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    let trace = session.trace().unwrap();
    for (name, args) in [
        ("force_think", json!({"grants":["dev"]})),
        ("load", json!({"path":"/etc/passwd"})),
        ("run_action", json!({})),
        ("read_ai_log", json!({"limit":101})),
        ("read_ai_log", json!({"limit":0})),
        ("read_ai_log", json!({"pattern":""})),
    ] {
        assert!(session.call(name, args).is_err());
        assert_eq!(session.trace().unwrap(), trace);
    }
    let page = session.call("read_ai_log", json!({"limit":1})).unwrap();
    let second = session
        .call("read_ai_log", json!({"after":page["next_after"],"limit":1}))
        .unwrap();
    assert_ne!(page["rows"], second["rows"]);
    session.call("load", json!({})).unwrap();
    assert_eq!(
        session.call("read_ai_log", json!({})).unwrap()["rows"],
        json!([])
    );
}
#[test]
fn bounded_frames_and_mcp_discovery_have_no_private_output() {
    let mut session = Session::new(fixture(), true).unwrap();
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
    let mut out = Vec::new();
    serve(Cursor::new(input), &mut out, &mut session).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(!text.contains("PRIVATE"));
    let mut out = Vec::new();
    assert!(serve(Cursor::new(vec![b'x'; 65537]), &mut out, &mut session).is_err());
    assert!(out.is_empty());
}
#[test]
fn distinct_llm_requests_in_one_plan_get_distinct_ids() {
    let mut setup = fixture();
    let mut second = setup["guest_script"]["calls"][0].clone();
    second["argument"]["input"] = json!({"prompt":"PRIVATE second request"});
    setup["guest_script"]["calls"]
        .as_array_mut()
        .unwrap()
        .push(second);
    let mut session = Session::new(setup, true).unwrap();
    session.call("load", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    let live = session.call("read_ai_log", json!({})).unwrap();
    assert_eq!(live["rows"].as_array().unwrap().len(), 4);
    session.call("load", json!({"replay":true})).unwrap();
    assert_eq!(session.call("read_ai_log", json!({})).unwrap(), live);
}
fn recorded_session(steps: usize) -> Session {
    let mut session = Session::new(fixture(), true).unwrap();
    session.call("load", json!({})).unwrap();
    for _ in 0..steps {
        assert_eq!(
            session.call("force_think", json!({})).unwrap()["status"],
            "committed"
        );
    }
    session
}

#[test]
fn scrub_to_zero_and_middle_reconstruct_exact_recorded_heads() {
    let mut setup = fixture();
    setup["guest_script"]["writes"] = json!({"/data/dev-head":"010203"});
    let mut session = Session::new(setup, true).unwrap();
    session.call("load", json!({})).unwrap();
    let zero = session.trace().unwrap();
    session.call("force_think", json!({})).unwrap();
    let middle = session.trace().unwrap();
    session.call("force_think", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    let full = session.trace().unwrap();
    session.call("scrub", json!({"steps":3})).unwrap();
    assert_eq!(session.trace().unwrap(), full);
    session.call("scrub", json!({"steps":1})).unwrap();
    assert_eq!(session.trace().unwrap(), middle);
    session.call("scrub", json!({"steps":0})).unwrap();
    assert_eq!(session.trace().unwrap(), zero);
    session.call("force_think", json!({})).unwrap();
    assert_eq!(session.trace().unwrap(), middle);
}

#[test]
fn scrub_then_force_think_branches_from_selected_prefix_without_future_rows() {
    let mut session = recorded_session(4);
    let original = session.trace().unwrap();
    rpc(&mut session, &[("scrub", json!({"steps":1}))]);
    let rows = session.call("read_ai_log", json!({})).unwrap();
    assert_eq!(rows["rows"].as_array().unwrap().len(), 1);
    let branch = rpc(&mut session, &[("force_think", json!({}))]);
    assert_eq!(branch[0]["step"], 1);
    let trace = session.trace().unwrap();
    assert_eq!(
        trace["records"],
        json!(original["records"].as_array().unwrap()[..2])
    );
    assert_eq!(
        session.call("read_ai_log", json!({})).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(session.call("scrub", json!({"steps":3})).is_err());
    assert!(
        session
            .control_journal()
            .iter()
            .any(|r| r["tool"] == "scrub" && r["dev"] == true)
    );
}

#[test]
fn scrub_failure_preserves_current_head() {
    let mut session = Session::new(fixture(), true).unwrap();
    assert!(session.call("scrub", json!({"steps":0})).is_err());
    assert!(session.trace().is_err());
    let mut session = recorded_session(2);
    let head = session.trace().unwrap();
    let rows = session.call("read_ai_log", json!({})).unwrap();
    assert!(session.call("scrub", json!({"steps":3})).is_err());
    assert_eq!(session.trace().unwrap(), head);
    assert_eq!(session.call("read_ai_log", json!({})).unwrap(), rows);
    session.call("force_think", json!({})).unwrap();
    assert_eq!(
        session.trace().unwrap()["records"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    // A recorded noncommitted step is not a prefix that scrub may adopt.
    let mut setup = fixture();
    setup["guest_script"]["usage"]["compute"] = json!(u64::MAX);
    let mut failed = Session::new(setup, true).unwrap();
    failed.call("load", json!({})).unwrap();
    assert_ne!(
        failed.call("force_think", json!({})).unwrap()["status"],
        "committed"
    );
    let head = failed.trace().unwrap();
    assert!(failed.call("scrub", json!({"steps":1})).is_err());
    assert_eq!(failed.trace().unwrap(), head);
    failed.call("scrub", json!({"steps":0})).unwrap();
}

#[test]
fn scrub_rejects_negative_fractional_out_of_range_and_unknown_arguments() {
    let mut session = recorded_session(2);
    let head = session.trace().unwrap();
    for args in [
        json!({"steps":-1}),
        json!({"steps":0.5}),
        json!({"steps":3}),
        json!({"steps":1,"path":"/etc/passwd"}),
        json!({}),
        json!({"steps":"1"}),
        json!({"steps":null}),
        json!({"steps":true}),
        json!({"steps":1.0}),
        json!({"steps":18446744073709551615u64}),
        json!([]),
    ] {
        assert!(session.call("scrub", args.clone()).is_err(), "{args}");
        assert_eq!(session.trace().unwrap(), head);
    }
}

#[test]
fn scrubbed_branch_replay_ai_metadata_rows_equal() {
    let mut session = recorded_session(4);
    let out = rpc(
        &mut session,
        &[
            ("scrub", json!({"steps":2})),
            ("force_think", json!({})),
            ("read_ai_log", json!({})),
            ("load", json!({"replay":true})),
            ("read_ai_log", json!({})),
        ],
    );
    assert_eq!(out[2], out[4]);
    assert_eq!(out[2]["rows"].as_array().unwrap().len(), 3);
    assert!(!out[2].to_string().contains("PRIVATE"));
    session.call("force_think", json!({})).unwrap();
    assert_eq!(
        session.trace().unwrap()["records"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn scrub_discovery_and_existing_session_budgets_are_retained() {
    let mut session = recorded_session(32);
    assert!(session.call("force_think", json!({})).is_err());
    session.call("scrub", json!({"steps":31})).unwrap();
    session.call("force_think", json!({})).unwrap();
    assert!(session.call("force_think", json!({})).is_err());
    let mut out = Vec::new();
    serve(
        Cursor::new(b"{\"id\":1,\"method\":\"tools/list\"}\n"),
        &mut out,
        &mut session,
    )
    .unwrap();
    let listing: Value = serde_json::from_slice(&out).unwrap();
    let scrub = listing["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "scrub")
        .unwrap();
    assert_eq!(scrub["inputSchema"]["required"], json!(["steps"]));
    assert_eq!(scrub["inputSchema"]["additionalProperties"], false);
    while session.control_journal().len() < 128 {
        session.call("scrub", json!({"steps":0})).unwrap();
    }
    let head = session.trace().unwrap();
    assert!(session.call("scrub", json!({"steps":0})).is_err());
    assert_eq!(session.trace().unwrap(), head);
}
