//! One Factory coglet, two unrelated embeddings. Each embedding injects only a
//! target profile (runtime target, docs, state schema, primitives, limits).
use super::*;
use coglet_factory::capability::{SkillPatch, script_digest};

const T1: &str = "11111111111111111111111111111111";
const T2: &str = "22222222222222222222222222222222";
const T3: &str = "33333333333333333333333333333333";

mod admission;

#[test]
fn hardcoded_prose_enters_the_existing_single_repair_path() {
    let mut h = TestHost::new();
    let mut target = drone();
    target["limits"]["max_code_bytes"] = json!(8192);
    configure_target(&mut h, target);
    send(&mut h, 1, T1, "describe", "Describe live state", None);
    reply(
        &mut h,
        3,
        json!({"outcome":"script","description":"Describe","params_schema":{"type":"object"},"code":format!("function run(ctx) {{ return {:?}; }}", "old advice ".repeat(310))}),
    );
    assert_eq!(
        prompt(&h, 1)["diagnostics"]["errors"][0]["code"],
        "hardcoded_prose"
    );
    reply(
        &mut h,
        5,
        json!({"outcome":"script","description":"Read state","params_schema":{"type":"object"},"code":"function run(ctx) { return ctx.state; }"}),
    );
    check_outcome(&h, "proposed", "healthy");
}
fn drone() -> serde_json::Value {
    json!({
        "runtime_target": "js-sandbox-v1",
        "target_docs": "DRONE API. async function run(ctx, params). ctx.drone.goto({x,y,z}) returns a receipt {ok,reason}. ctx.drone.land() lands. ctx.cancelled() is true once the operator stops the skill.",
        "state_schema": {"battery_pct": "number", "position": {"x": "number", "y": "number", "z": "number"}},
        "primitives": {
            "drone.goto": {"description": "Fly to a coordinate", "args_schema": {"x": "number", "y": "number", "z": "number"}, "constraints": ["z <= 120"]},
            "drone.land": {"description": "Land in place"}
        },
        "limits": {"max_code_bytes": 512, "max_trial_steps": 64, "allowed_syntax": ["es2020"], "forbidden_tokens": ["eval(", "fetch("]}
    })
}

fn browser() -> serde_json::Value {
    json!({
        "runtime_target": "browser-script-v2",
        "target_docs": "BROWSER API. export default async (page, params). page.click(selector), page.text(selector), page.waitFor(selector). Receipts are {status}.",
        "state_schema": {"url": "string", "title": "string", "dom_ready": "boolean"},
        "primitives": {
            "page.click": {"description": "Click a CSS selector", "args_schema": {"selector": "string"}},
            "page.text": {"description": "Read text of a selector"}
        },
        "limits": {"max_code_bytes": 1024, "max_trial_steps": 500}
    })
}

fn configure_target(h: &mut TestHost, target: serde_json::Value) {
    Repository::new(h)
        .create_object(&object(
            POLICY,
            "policy",
            "active",
            json!({"owner": event("factory.ticket", 1, []).source,
                "reply_sender": GATEWAY, "model": "mock", "target": target}),
        ))
        .unwrap();
}

fn request(
    seq: u64,
    ticket: &str,
    name: &str,
    goal: &str,
    feedback: Option<serde_json::Value>,
) -> Event {
    let mut body =
        json!({"ticket": ticket, "skill_name": name, "goal": goal, "expires_at": seq + 1000});
    if let Some(feedback) = feedback {
        body["trial_feedback"] = feedback;
    }
    event(
        "factory.ticket",
        seq,
        [("capability", Value::Text(body.to_string()))],
    )
}

fn send(
    h: &mut TestHost,
    seq: u64,
    ticket: &str,
    name: &str,
    goal: &str,
    feedback: Option<serde_json::Value>,
) {
    let wake = inbox(h, request(seq, ticket, name, goal, feedback), seq);
    h.run(wake);
}

fn reply(h: &mut TestHost, now: u64, raw: serde_json::Value) {
    let reply = response(h, &raw.to_string());
    let wake = inbox(h, reply, now);
    h.run(wake);
}

fn prompt(h: &TestHost, index: usize) -> serde_json::Value {
    serde_json::from_str(h.staged[index].input["prompt"].as_text().unwrap()).unwrap()
}

fn slot(h: &TestHost) -> serde_json::Value {
    h.get(SLOT).1
}

fn proposal(h: &TestHost) -> String {
    h.logs.last().unwrap().fields["proposal_id"]
        .as_text()
        .unwrap()
        .to_owned()
}

#[test]
fn same_factory_synthesizes_persistent_script_for_a_drone_target() {
    let mut h = TestHost::new();
    configure_target(&mut h, drone());
    send(
        &mut h,
        1,
        T1,
        "patrol-leg",
        "Fly the given waypoints in a loop until stopped, landing if battery < 20",
        None,
    );
    let p = prompt(&h, 0);
    assert!(
        p["target"]["target_docs"]
            .as_str()
            .unwrap()
            .contains("DRONE API")
    );
    assert_eq!(p["target"]["runtime_target"], "js-sandbox-v1");
    assert_eq!(p["target"]["state_schema"]["battery_pct"], "number");
    assert!(p["target"]["primitives"]["drone.goto"].is_object());
    assert!(
        p["instruction"]
            .as_str()
            .unwrap()
            .contains("never missing primitives")
    );
    let code = "export async function run(ctx, p) {\n while (!ctx.cancelled()) {\n  if (ctx.state.battery_pct < 20) { await ctx.drone.land(); return; }\n  for (const w of p.waypoints) { const r = await ctx.drone.goto(w); if (!r.ok) return r; }\n }\n}";
    reply(
        &mut h,
        3,
        json!({"outcome": "script", "description": "Patrol waypoints until cancelled",
        "params_schema": {"type": "object", "properties": {"waypoints": {"type": "array"}}, "required": ["waypoints"]},
        "code": code}),
    );
    check_outcome(&h, "proposed", "healthy");
    let patch = slot(&h)["outcome"]["patch"].clone();
    assert_eq!(patch["kind"], "script");
    assert_eq!(patch["id"], "learned_patrol_leg");
    assert_eq!(patch["target"], "js-sandbox-v1");
    assert_eq!(patch["code"], code);
    assert_eq!(patch["digest"], script_digest(code));
    assert!(patch["digest"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(patch["max_trial_steps"], 64);
    assert_eq!(patch["params_schema"]["required"][0], "waypoints");
    assert_eq!(patch["catalog"], slot(&h)["catalog"]);
    let key = proposal(&h);
    assert_eq!(h.get(&key).1, patch);
    let mut repo = Repository::new(&mut h);
    let Some(SkillPatch::Script(script)) = repo.retained_skill_patch(&key).unwrap() else {
        panic!("expected a retained script")
    };
    assert_eq!(script.digest, script_digest(code));
    assert!(repo.retained_skill_recipe(&key).unwrap().is_none());
}

#[test]
fn same_factory_synthesizes_parameterized_script_for_a_browser_target() {
    let mut h = TestHost::new();
    configure_target(&mut h, browser());
    send(
        &mut h,
        1,
        T1,
        "click-until-gone",
        "Click the selector given as a parameter until it disappears",
        None,
    );
    let p = prompt(&h, 0);
    assert!(
        p["target"]["target_docs"]
            .as_str()
            .unwrap()
            .contains("BROWSER API")
    );
    assert!(!p.to_string().contains("DRONE"));
    assert_eq!(p["target"]["state_schema"]["dom_ready"], "boolean");
    reply(
        &mut h,
        3,
        json!({"outcome": "script", "description": "Click a selector repeatedly",
        "params_schema": {"type": "object", "properties": {"selector": {"type": "string"}}},
        "code": "export default async (page, p) => { while (await page.text(p.selector)) { await page.click(p.selector); } }"}),
    );
    check_outcome(&h, "proposed", "healthy");
    let patch = slot(&h)["outcome"]["patch"].clone();
    assert_eq!(patch["id"], "learned_click_until_gone");
    assert_eq!(patch["target"], "browser-script-v2");
    assert_eq!(patch["max_trial_steps"], 500);
    assert_eq!(
        patch["params_schema"]["properties"]["selector"]["type"],
        "string"
    );
}

#[test]
fn loops_and_parameters_never_become_missing_primitive_claims() {
    let mut h = TestHost::new();
    configure_target(&mut h, drone());
    send(&mut h, 1, T1, "patrol", "Patrol forever", None);
    reply(
        &mut h,
        3,
        json!({"outcome": "requires_new_primitive_or_world_capability",
        "primitive": "loop_until_cancelled", "reason": "needs a loop"}),
    );
    assert_eq!(h.get(SLOT).0, "pending");
    assert_eq!(h.staged.len(), 2);
    let repair = prompt(&h, 1);
    assert_eq!(
        repair["diagnostics"]["errors"][0]["code"],
        "control_flow_is_not_a_primitive"
    );
    assert!(
        repair["instruction"]
            .as_str()
            .unwrap()
            .contains("Repair pass")
    );
    reply(
        &mut h,
        4,
        json!({"outcome": "script", "description": "Patrol",
        "params_schema": {"type": "object"}, "code": "while (!ctx.cancelled()) { await ctx.drone.goto(p.a); }"}),
    );
    check_outcome(&h, "proposed", "healthy");

    // The repair is bounded: a second control-flow claim is final.
    send(
        &mut h,
        10,
        T2,
        "patrol-two",
        "Patrol with a parameter",
        None,
    );
    for now in [12, 13] {
        reply(
            &mut h,
            now,
            json!({"outcome": "requires_new_primitive_or_world_capability",
            "primitive": "parameters", "reason": "needs params"}),
        );
    }
    check_outcome(&h, "rejected", "healthy");
    assert_eq!(h.staged.len(), 4);
}

#[test]
fn genuinely_missing_primitive_is_reported_with_its_name() {
    let mut h = TestHost::new();
    configure_target(&mut h, drone());
    send(
        &mut h,
        1,
        T1,
        "photo",
        "Take a photograph at each waypoint",
        None,
    );
    reply(
        &mut h,
        3,
        json!({"outcome": "requires_new_primitive_or_world_capability",
        "primitive": "camera.capture", "reason": "no camera primitive is advertised"}),
    );
    check_outcome(&h, "requires_new_primitive_or_world_capability", "healthy");
    assert_eq!(
        h.logs.last().unwrap().fields["missing_primitive"].as_text(),
        Some("camera.capture")
    );
    assert_eq!(h.staged.len(), 1);
    // An advertised primitive is not missing: the model must use it from code.
    send(&mut h, 10, T2, "land-it", "Land when done", None);
    reply(
        &mut h,
        12,
        json!({"outcome": "requires_new_primitive_or_world_capability",
        "primitive": "drone.land", "reason": "x"}),
    );
    assert_eq!(
        prompt(&h, 2)["diagnostics"]["errors"][0]["code"],
        "primitive_is_advertised"
    );
}

#[test]
fn invalid_script_gets_one_repair_with_structured_diagnostics_then_is_rejected() {
    let mut h = TestHost::new();
    configure_target(&mut h, drone());
    send(&mut h, 1, T1, "big", "Patrol", None);
    let oversized = "x".repeat(513);
    reply(
        &mut h,
        3,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "object"}, "code": oversized}),
    );
    assert_eq!(h.get(SLOT).0, "pending");
    assert_eq!(
        prompt(&h, 1)["diagnostics"]["errors"][0]["code"],
        "code_too_large"
    );
    reply(
        &mut h,
        4,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "object"}, "code": "eval('x')"}),
    );
    check_outcome(&h, "rejected", "healthy");
    assert_eq!(
        slot(&h)["outcome"]["diagnostics"]["errors"][0]["code"],
        "forbidden_token"
    );
    assert_eq!(h.staged.len(), 2);
    // Rejected tickets retain no patch.
    let key = proposal_key(&mut h);
    assert!(
        Repository::new(&mut h)
            .retained_skill_patch(&key)
            .unwrap()
            .is_none()
    );

    // A repair that fixes the script is proposed.
    send(&mut h, 10, T2, "fixed", "Patrol", None);
    reply(
        &mut h,
        12,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "string"}, "code": "ok()"}),
    );
    assert_eq!(
        prompt(&h, 3)["diagnostics"]["errors"][0]["code"],
        "bad_params_schema"
    );
    reply(
        &mut h,
        13,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "object"}, "code": "ok()"}),
    );
    check_outcome(&h, "proposed", "healthy");
}

fn proposal_key(h: &mut TestHost) -> String {
    let rows = Repository::new(h)
        .query_objects("factory_capability_proposal", "rejected", 16, 65536, None)
        .unwrap()
        .items;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].data_json, "{}");
    rows[0].id.clone()
}

#[test]
fn trial_feedback_admits_exactly_one_repair_of_a_retained_script() {
    let mut h = TestHost::new();
    configure_target(&mut h, browser());
    send(
        &mut h,
        1,
        T1,
        "scraper",
        "Read the title for each URL param",
        None,
    );
    let code = "export default async (page, p) => { return await page.text('h1'); }";
    reply(
        &mut h,
        3,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "object"}, "code": code}),
    );
    let first = proposal(&h);
    let feedback = |proposal: &str, digest: &str| {
        json!({
        "proposal_id": proposal, "digest": digest,
        "diagnostics": {"step": 3, "error": "selector_not_found", "receipt": {"status": "missing"}}})
    };
    // Wrong digest and unknown rows are refused before any LLM call.
    for bad in [
        feedback(&first, &script_digest("other")),
        feedback(
            "factory-capability-proposal-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            &script_digest(code),
        ),
    ] {
        let wake = inbox(&mut h, request(10, T2, "scraper", "g", Some(bad)), 10);
        assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
    }
    assert_eq!(h.staged.len(), 1);
    send(
        &mut h,
        11,
        T2,
        "scraper",
        "Read the title for each URL param",
        Some(feedback(&first, &script_digest(code))),
    );
    let p = prompt(&h, 1);
    assert_eq!(p["previous_script"]["code"], code);
    assert_eq!(p["diagnostics"]["error"], "selector_not_found");
    assert!(p["instruction"].as_str().unwrap().contains("trialed"));
    let fixed = "export default async (page, p) => { await page.waitFor('h1'); return await page.text('h1'); }";
    reply(
        &mut h,
        13,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "object"}, "code": fixed}),
    );
    check_outcome(&h, "proposed", "healthy");
    let patch = slot(&h)["outcome"]["patch"].clone();
    assert_eq!(patch["repaired_from"], first.as_str());
    assert_eq!(patch["digest"], script_digest(fixed));
    // A repaired script cannot be repaired again.
    let second = proposal(&h);
    let wake = inbox(
        &mut h,
        request(
            20,
            T3,
            "scraper",
            "g",
            Some(feedback(&second, &script_digest(fixed))),
        ),
        20,
    );
    assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
}

#[test]
fn recipe_runtime_and_legacy_policies_do_not_admit_scripts() {
    let recipe_target = json!({
        "runtime_target": "recipe-v1", "target_docs": "Static recipes only.",
        "state_schema": {}, "primitives": {}, "limits": {}});
    let mut h = TestHost::new();
    Repository::new(&mut h)
        .create_object(&object(POLICY, "policy", "active", json!({
            "owner": event("factory.ticket", 1, []).source, "reply_sender": GATEWAY, "model": "mock",
            "primitives": {"navigate": {"description": "Move", "observed_bindings": {"a": {"point": "x"}}}},
            "target": recipe_target})))
        .unwrap();
    send(&mut h, 1, T1, "route", "Go", None);
    let p = prompt(&h, 0);
    assert!(
        p["instruction"]
            .as_str()
            .unwrap()
            .contains("static recipes only")
    );
    reply(
        &mut h,
        3,
        json!({"outcome": "script", "description": "d", "params_schema": {"type": "object"}, "code": "x"}),
    );
    check_outcome(&h, "outside_boundary", "healthy");
    // Trial feedback is meaningless for a recipe-only target.
    let wake = inbox(
        &mut h,
        request(
            10,
            T2,
            "route",
            "g",
            Some(json!({
        "proposal_id": "factory-capability-proposal-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "digest": "sha256:00", "diagnostics": {}})),
        ),
        10,
    );
    assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
}

#[test]
fn invalid_target_profiles_make_the_policy_unusable() {
    for mutate in [
        |t: &mut serde_json::Value| t["runtime_target"] = json!("Bad Target"),
        |t: &mut serde_json::Value| t["target_docs"] = json!(""),
        |t: &mut serde_json::Value| t["limits"]["max_code_bytes"] = json!(1_000_000),
        |t: &mut serde_json::Value| t["limits"]["max_trial_steps"] = json!(0),
        |t: &mut serde_json::Value| {
            t["primitives"]["tools.request_capability"] = json!({"description": "x"})
        },
        |t: &mut serde_json::Value| t["unknown"] = json!(1),
    ] {
        let mut target = drone();
        mutate(&mut target);
        let mut h = TestHost::new();
        configure_target(&mut h, target);
        let wake = inbox(&mut h, request(1, T1, "x", "g", None), 1);
        assert_eq!(h.run_failure(wake, false), Err(HostError::InvalidArgument));
        assert!(h.staged.is_empty());
    }
}
