//! Admission through the ordinary policy row and ticket wake, not a validator shortcut.
use super::*;

fn query_target() -> serde_json::Value {
    let variants: Vec<_> = (0..24)
        .map(|i| {
            json!({
                "type": "object", "additionalProperties": false,
                "properties": {"kind": {"const": format!("query_{i}")},
                    "radius": {"type": "integer", "minimum": 1, "maximum": 64},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 128}},
                "required": ["kind", "radius", "limit"]
            })
        })
        .collect();
    let mut target = drone();
    target["primitives"] = json!({"world.query": {
        "description": "Read a bounded snapshot. ".repeat(15)[..345].to_owned(),
        "args_schema": {"oneOf": variants},
        "constraints": ["Read only; bounded radius and result count; current grants required"]
    }});
    target
}

fn admit(target: serde_json::Value) -> TestHost {
    let mut h = TestHost::new();
    configure_target(&mut h, target.clone());
    send(&mut h, 1, T1, "query", "Read the requested snapshot", None);
    assert_eq!(h.staged.len(), 1);
    assert_eq!(prompt(&h, 0)["target"]["primitives"], target["primitives"]);
    h
}

fn refuse(target: serde_json::Value) {
    let mut h = TestHost::new();
    configure_target(&mut h, target);
    let wake = inbox(&mut h, request(1, T1, "query", "Read snapshot", None), 1);
    assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
    assert!(h.staged.is_empty());
    assert!(h.timers.is_empty());
}

#[test]
fn expanded_query_schema_survives_normal_factory_admission() {
    let target = query_target();
    assert!(
        target["primitives"]["world.query"]["args_schema"]
            .to_string()
            .len()
            > 4096
    );
    assert_eq!(
        target["primitives"]["world.query"]["description"]
            .as_str()
            .unwrap()
            .len(),
        345
    );
    let mut h = admit(target);
    reply(
        &mut h,
        3,
        json!({"outcome":"script", "description":"Read snapshot",
        "params_schema":{"type":"object"},
        "code":"async function run(ctx) { return await ctx.act('world.query', {kind:'query_0', radius:1, limit:1}); }"}),
    );
    check_outcome(&h, "proposed", "healthy");
}

fn schema_bytes(bytes: usize) -> serde_json::Value {
    let mut schema = json!({"type":"object", "description":""});
    let overhead = schema.to_string().len();
    schema["description"] = json!("x".repeat(bytes - overhead));
    assert_eq!(schema.to_string().len(), bytes);
    schema
}

#[test]
fn target_entry_exact_byte_limits_and_one_over() {
    let mut target = query_target();
    target["primitives"]["world.query"]["args_schema"] = schema_bytes(16 * 1024);
    // Byte limits, not character counts.
    target["primitives"]["world.query"]["description"] = json!("é".repeat(512));
    admit(target.clone());
    let mut over = target.clone();
    over["primitives"]["world.query"]["description"] = json!(format!("{}x", "é".repeat(512)));
    refuse(over);
    target["primitives"]["world.query"]["args_schema"] = schema_bytes(16 * 1024 + 1);
    refuse(target);
}

#[test]
fn target_policy_aggregate_limit_is_not_multiplied_by_entry_count() {
    let mut h = TestHost::new();
    let mut target = query_target();
    target["primitives"]["world.query"]["args_schema"] = schema_bytes(16 * 1024);
    target["primitives"]["world.other"] = target["primitives"]["world.query"].clone();
    target["primitives"]["world.other"]["args_schema"] = schema_bytes(12 * 1024);
    configure_target(&mut h, target);
    let mut policy = h.get(POLICY).1;
    let size = policy.to_string().len();
    // JSON whitespace still consumes the serialized policy envelope.
    let exact = format!("{}{}", policy, " ".repeat(32 * 1024 - size));
    h.db.execute(
        "UPDATE objects SET data_json=?1 WHERE id=?2",
        params![exact, POLICY],
    )
    .unwrap();
    send(&mut h, 1, T1, "query", "Read snapshot", None);
    assert_eq!(h.staged.len(), 1);
    // Every entry remains within its individual limit, but their sum is refused.
    policy["target"]["primitives"]["world.other"]["args_schema"] = schema_bytes(16 * 1024);
    refuse(policy["target"].clone());
    let mut h = TestHost::new();
    configure_target(&mut h, policy["target"].clone());
    h.db.execute(
        "UPDATE objects SET data_json=?1 WHERE id=?2",
        params![format!("{exact} "), POLICY],
    )
    .unwrap();
    let wake = inbox(&mut h, request(1, T1, "query", "Read snapshot", None), 1);
    assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
    assert!(h.staged.is_empty());
}

#[test]
fn expanded_target_malformed_controls_fail_before_model_dispatch() {
    for mutate in [
        |t: &mut serde_json::Value| {
            t["primitives"]["world.query"]["description"] = json!("bad\u{0000}text")
        },
        |t: &mut serde_json::Value| t["primitives"]["world.query"]["constraints"] = json!([42]),
        |t: &mut serde_json::Value| t["primitives"]["world.query"]["unexpected"] = json!(true),
        |t: &mut serde_json::Value| {
            t["primitives"]["world.query"]["constraints"] = json!(["x".repeat(257)])
        },
    ] {
        let mut target = query_target();
        mutate(&mut target);
        refuse(target);
    }
    // Invalid JSON is rejected by the normal row parser too.
    let mut h = TestHost::new();
    configure_target(&mut h, query_target());
    h.db.execute(
        "UPDATE objects SET data_json=?1 WHERE id=?2",
        params!["{\"target\":", POLICY],
    )
    .unwrap();
    let wake = inbox(&mut h, request(1, T1, "query", "Read snapshot", None), 1);
    assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
    assert!(h.staged.is_empty());
}
