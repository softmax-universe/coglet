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
