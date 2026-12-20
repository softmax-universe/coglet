//! Authenticated wake, async calls and real SQLite repository transactions.
use super::*;
use coglet_factory::capability::SkillArgument;

mod habit_telemetry;
mod habits;
mod targets;

const POLICY: &str = "factory-capability-policy";
const SLOT: &str = "factory-capability-slot";
const TICKET: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_TICKET: &str = "cccccccccccccccccccccccccccccccc";
const THIRD_TICKET: &str = "dddddddddddddddddddddddddddddddd";
const GATEWAY: &str = "coglet:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

fn configure(h: &mut TestHost) {
    Repository::new(h)
        .create_object(&object(POLICY, "policy", "active", json!({
            "owner": event("factory.ticket", 1, []).source,
            "reply_sender": GATEWAY, "model": "mock",
            "primitives": {
                "navigate": {"description": "Move to an observed waypoint",
                    "observed_bindings": {"start": {"point": "entry"}, "finish": {"point": "exit"}}},
                "sample": {"description": "Record an observation",
                    "observed_bindings": {"at_entry": {"point": "entry", "count": 2, "record": true}}}
            }
        })))
        .unwrap();
}

fn command(seq: u64, ticket: &str, deadline: u64) -> Event {
    event("factory.ticket", seq, [("capability", Value::Text(json!({
        "ticket": ticket, "skill_name": "inspection-route", "goal": "Visit the entry, record observations, then move to the exit",
        "expires_at": deadline
    }).to_string()))])
}

fn inbox(h: &mut TestHost, inner: Event, now: u64) -> Event {
    let file = h.files.entry("/data/inbox.jsonl".into()).or_default();
    let index = file.iter().filter(|b| **b == b'\n').count() as u64;
    let id = format!("{index:032x}");
    let line = json!({"index": index, "id": id, "sender": inner.source, "event": inner});
    file.extend(format!("{line}\n").bytes());
    let mut wake = event(
        "runtime.inbox",
        now,
        [
            ("index", Value::Integer(index.into())),
            ("id", Value::Text(id)),
        ],
    );
    wake.correlation_id = inner.correlation_id;
    wake
}

fn submit(h: &mut TestHost, seq: u64, ticket: &str, deadline: u64) -> Event {
    let wake = inbox(h, command(seq, ticket, deadline), seq);
    h.run(wake.clone());
    wake
}

fn response(h: &TestHost, text: &str) -> Event {
    let id = h.staged.last().unwrap().id.clone();
    let mut reply = event(
        "llm.reply",
        100,
        [
            ("request_id", Value::Text(id.clone())),
            ("status", Value::Text("succeeded".into())),
            (
                "output",
                Value::Map(vec![(Value::Text("text".into()), Value::Text(text.into()))]),
            ),
        ],
    );
    reply.source = GATEWAY.into();
    reply.correlation_id = id;
    reply
}

fn check_outcome(h: &TestHost, status: &str, health: &str) {
    assert_eq!(h.get(SLOT).0, status);
    let log = h.logs.last().unwrap();
    assert_eq!(log.fields["status"].as_text(), Some(status));
    assert_eq!(log.fields["health"].as_text(), Some(health));
    assert!(
        log.message
            .split(|c: char| !c.is_ascii_hexdigit())
            .all(|word| word.len() < 32),
        "summary leaked a hex identifier: {}",
        log.message
    );
    assert_eq!(h.count("outbox"), 0);
}

#[test]
fn capability_composes_grounded_waypoints_through_authenticated_wake() {
    let mut h = TestHost::new();
    configure(&mut h);
    let original = submit(&mut h, 1, TICKET, 20);
    h.run(original.clone());
    assert_eq!(h.staged.len(), 1);
    assert_eq!(h.timers.len(), 1);
    let prompt: serde_json::Value =
        serde_json::from_str(h.staged[0].input["prompt"].as_text().unwrap()).unwrap();
    assert_eq!(
        prompt["primitives"]["navigate"]["observed_bindings"]["finish"]["point"],
        "exit"
    );
    let recipe = r#"{"outcome":"compose","steps":[{"primitive":"navigate","binding":"start"},{"primitive":"sample","binding":"at_entry"},{"primitive":"navigate","binding":"finish"}]}"#;
    let reply = response(&h, recipe);
    h.run(reply.clone()); // Direct event cannot finish capability work.
    assert_eq!(h.get(SLOT).0, "pending");
    let mut forged = reply.clone();
    forged.source = event("llm.reply", 1, []).source;
    let forged = inbox(&mut h, forged, 2);
    h.run(forged);
    let mut misbound = reply.clone();
    misbound.correlation_id = TICKET.into();
    let misbound = inbox(&mut h, misbound, 3);
    h.run(misbound);
    assert_eq!(h.get(SLOT).0, "pending");
    let wake = inbox(&mut h, reply.clone(), 4);
    h.run(wake.clone());
    check_outcome(&h, "proposed", "healthy");
    let (_, slot, version) = h.get(SLOT);
    assert_eq!(
        slot["outcome"]["patch"]["format"],
        "memory.skills.recipe.v1"
    );
    let patch = &slot["outcome"]["patch"];
    assert_eq!(patch["catalog"], slot["catalog"]);
    assert_eq!(patch["target"], "memory/skills");
    assert_eq!(patch["skill_name"], "inspection-route");
    let proposal = h.logs[0].fields["proposal_id"]
        .as_text()
        .unwrap()
        .to_owned();
    assert!(!h.logs[0].message.contains(&proposal));
    assert_eq!(&h.get(&proposal).1, patch);
    assert_eq!(
        slot["outcome"]["patch"]["steps"],
        json!([
            {"primitive":"navigate","args":{"point":"entry"}},
            {"primitive":"sample","args":{"point":"entry","count":2,"record":true}},
            {"primitive":"navigate","args":{"point":"exit"}}
        ])
    );
    h.run(wake);
    assert_eq!(h.get(SLOT).2, version);
    assert_eq!(h.logs.len(), 1);
    submit(&mut h, 5, OTHER_TICKET, 22);
    let stale_reply = inbox(&mut h, reply, 6);
    h.run(stale_reply);
    assert_eq!(h.get(SLOT).0, "pending");
    assert!(matches!(
        h.run_failure(original, false),
        Err(HostError::Conflict)
    ));
    assert_eq!(h.staged.len(), 2);
    let reply = response(&h, recipe);
    let wake = inbox(&mut h, reply, 7);
    h.run(wake);
    assert_eq!(&h.get(&proposal).1, patch);
    let next = h.logs.last().unwrap().fields["proposal_id"]
        .as_text()
        .unwrap();
    assert_ne!(next, proposal);
    assert_eq!(h.get(next).1["skill_id"], patch["skill_id"]);
    let retained = Repository::new(&mut h)
        .retained_skill_recipe(&proposal)
        .unwrap()
        .unwrap();
    assert_eq!(retained.skill_id, patch["skill_id"]);
    assert_eq!(retained.skill_name, "inspection-route");
    assert_eq!(retained.catalog, patch["catalog"]);
    assert_eq!(
        retained
            .steps
            .iter()
            .map(|step| step.primitive.as_str())
            .collect::<Vec<_>>(),
        ["navigate", "sample", "navigate"]
    );
    assert_eq!(
        retained.steps[0].args,
        [("point".into(), SkillArgument::Text("entry".into()))].into()
    );
    assert_eq!(
        retained.steps[1].args,
        [
            ("point".into(), SkillArgument::Text("entry".into())),
            ("count".into(), SkillArgument::Integer(2)),
            ("record".into(), SkillArgument::Boolean(true)),
        ]
        .into()
    );
    assert_eq!(
        retained.steps[2].args,
        [("point".into(), SkillArgument::Text("exit".into()))].into()
    );
    let reused_ticket = inbox(&mut h, command(8, TICKET, 24), 8);
    assert!(matches!(
        h.run_failure(reused_ticket, false),
        Err(HostError::Conflict)
    ));
    assert_eq!(h.staged.len(), 2);
}

#[test]
fn capability_distinguishes_semantic_rejection_from_invalid_provider_output() {
    for (raw, status, health) in [
        (
            r#"{"outcome":"outside_boundary"}"#,
            "outside_boundary",
            "healthy",
        ),
        (
            r#"{"outcome":"compose","steps":[{"primitive":"navigate","binding":"start"},{"primitive":"sample","binding":"finish"}]}"#,
            "outside_boundary",
            "healthy",
        ),
        (
            r#"{"outcome":"compose","steps":[{"primitive":"navigate","binding":"start"},{"primitive":"install","binding":"ok"}]}"#,
            "outside_boundary",
            "healthy",
        ),
        (
            r#"{"outcome":"compose","steps":[{"primitive":"navigate","binding":"start","args":{"point":"foreign"}}]}"#,
            "invalid_response",
            "degraded",
        ),
        ("truncated {", "invalid_response", "degraded"),
    ] {
        let mut h = TestHost::new();
        configure(&mut h);
        submit(&mut h, 1, TICKET, 20);
        let reply = response(&h, raw);
        let wake = inbox(&mut h, reply, 2);
        h.run(wake);
        check_outcome(&h, status, health);
        assert!(h.get(SLOT).1["outcome"].get("patch").is_none());
        replace_terminal(&mut h, 3, OTHER_TICKET);
        assert_retained_conflict(&mut h, 5, TICKET, status);
    }
}

#[test]
fn capability_reconsiders_null_and_can_compose_a_waypoint_route() {
    let mut h = TestHost::new();
    configure(&mut h);
    submit(&mut h, 1, TICKET, 20);
    let reply = response(&h, "null");
    let first = inbox(&mut h, reply, 2);
    h.run(first.clone());
    let (_, pending, version) = h.get(SLOT);
    assert_eq!(pending["request"]["expires_at"], 20);
    assert_eq!(pending["reconsidered"], true);
    assert_eq!(h.timers.len(), 1);
    assert_eq!(h.staged.len(), 2);
    assert_ne!(h.staged[0].id, h.staged[1].id);
    assert!(
        h.staged[1].input["prompt"]
            .as_text()
            .unwrap()
            .contains("Reconsider")
    );
    assert!(h.logs.is_empty());
    h.run(first);
    assert_eq!(h.get(SLOT).2, version);
    assert_eq!(h.staged.len(), 2);
    let recipe = r#"{"outcome":"compose","steps":[{"primitive":"navigate","binding":"start"},{"primitive":"navigate","binding":"finish"}]}"#;
    let reply = response(&h, recipe);
    let wake = inbox(&mut h, reply, 4);
    h.run(wake);
    check_outcome(&h, "proposed", "healthy");
    assert_eq!(
        h.get(SLOT).1["outcome"]["patch"]["steps"],
        json!([
            {"primitive":"navigate","args":{"point":"entry"}},
            {"primitive":"navigate","args":{"point":"exit"}}
        ])
    );
}

#[test]
fn capability_reconsiders_impossible_once_with_original_deadline() {
    for (now, status, health) in [(3, "impossible", "healthy"), (20, "timed_out", "degraded")] {
        let mut h = TestHost::new();
        configure(&mut h);
        submit(&mut h, 1, TICKET, 20);
        let reply = response(&h, r#"{"outcome":"impossible"}"#);
        let wake = inbox(&mut h, reply, 2);
        h.run(wake);
        assert_eq!(h.get(SLOT).0, "pending");
        let reply = response(&h, "null");
        let wake = inbox(&mut h, reply, now);
        h.run(wake);
        check_outcome(&h, status, health);
        assert_eq!(h.staged.len(), 2);
        assert_eq!(h.timers.len(), 1);
        replace_terminal(&mut h, now + 1, OTHER_TICKET);
        assert_retained_conflict(&mut h, now + 3, TICKET, status);
    }
}

#[test]
fn executive_cannot_create_reserved_capability_objects() {
    for key in [
        POLICY,
        SLOT,
        "factory-capability-proposal-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let mut h = TestHost::new();
        h.run(task_event("task.failed", 1));
        h.run(h.response(
            2,
            vec![Decision::CreateGoal {
                id: key.into(),
                description: "Create a goal".into(),
                priority: 1,
                budget: 1,
            }],
        ));
        assert!(Repository::new(&mut h).get_object(key).unwrap().is_none());
    }
}

#[test]
fn capability_rejects_stale_catalog_and_records_deadline_and_provider_faults() {
    let mut h = TestHost::new();
    configure(&mut h);
    submit(&mut h, 1, TICKET, 20);
    let mut repo = Repository::new(&mut h);
    let mut policy = repo.get_object(POLICY).unwrap().unwrap();
    policy.updated_at = 2;
    repo.update_object(&policy).unwrap();
    let reply = response(&h, "null");
    let wake = inbox(&mut h, reply, 3);
    h.run(wake);
    check_outcome(&h, "stale", "healthy");
    submit(&mut h, 4, OTHER_TICKET, 21);
    let timer_id = h.timers[1]["id"].as_str().unwrap().to_owned();
    let mut timer = event("runtime.timer", 21, [("id", Value::Text(timer_id.clone()))]);
    timer.correlation_id = timer_id;
    h.run(timer.clone());
    check_outcome(&h, "timed_out", "degraded");
    h.run(timer);
    assert_eq!(h.logs.len(), 2);

    submit(&mut h, 22, THIRD_TICKET, 30);
    let mut reply = response(&h, "null");
    reply.payload.remove("output");
    reply
        .payload
        .insert("status".into(), Value::Text("failed".into()));
    reply.payload.insert(
        "error".into(),
        Value::Map(vec![
            (Value::Text("code".into()), Value::Text("internal".into())),
            (
                Value::Text("message".into()),
                Value::Text(THIRD_TICKET.into()),
            ),
            (Value::Text("retryable".into()), Value::Bool(false)),
        ]),
    );
    let wake = inbox(&mut h, reply, 23);
    h.run(wake);
    check_outcome(&h, "provider_failed", "degraded");
    assert_retained_conflict(&mut h, 24, TICKET, "stale");
    assert_retained_conflict(&mut h, 25, OTHER_TICKET, "timed_out");
    replace_terminal(&mut h, 26, "ffffffffffffffffffffffffffffffff");
    assert_retained_conflict(&mut h, 28, THIRD_TICKET, "provider_failed");
}

fn replace_terminal(h: &mut TestHost, seq: u64, ticket: &str) {
    submit(h, seq, ticket, seq + 10);
    let reply = response(h, r#"{"outcome":"outside_boundary"}"#);
    let wake = inbox(h, reply, seq + 1);
    h.run(wake);
    check_outcome(h, "outside_boundary", "healthy");
}

fn assert_retained_conflict(h: &mut TestHost, seq: u64, ticket: &str, status: &str) {
    let staged = h.staged.len();
    let slot = h.get(SLOT);
    assert_ne!(slot.1["request"]["ticket"], ticket);
    assert_ne!(slot.0, "pending");
    let wake = inbox(h, command(seq, ticket, seq + 10), seq);
    assert_eq!(h.run_failure(wake, false), Err(HostError::Conflict));
    assert_eq!(h.staged.len(), staged);
    assert_eq!(h.get(SLOT), slot);

    let mut repo = Repository::new(h);
    let rows = repo
        .query_objects("factory_capability_proposal", status, 16, 65536, None)
        .unwrap()
        .items;
    assert!(!rows.is_empty());
    for row in rows {
        assert_eq!(row.data_json, "{}");
        assert!(repo.retained_skill_recipe(&row.id).unwrap().is_none());
    }
}

#[test]
fn capability_retains_legacy_terminal_slot_before_replacing_it() {
    let mut h = TestHost::new();
    configure(&mut h);
    replace_terminal(&mut h, 1, TICKET);
    // Model a pre-retention database containing only the terminal singleton.
    assert_eq!(
        h.db.execute(
            "DELETE FROM objects WHERE type = ?1",
            ["factory_capability_proposal"],
        )
        .unwrap(),
        1
    );
    replace_terminal(&mut h, 3, OTHER_TICKET);
    assert_retained_conflict(&mut h, 5, TICKET, "outside_boundary");
}

#[test]
fn capability_is_opt_in_and_staging_failure_rolls_back() {
    let mut h = TestHost::new();
    let direct = command(1, TICKET, 20);
    h.run(direct.clone());
    let wake = inbox(&mut h, direct, 1);
    assert!(matches!(
        h.run_failure(wake.clone(), false),
        Err(HostError::PermissionDenied)
    ));
    configure(&mut h);
    let mut unauthorized = command(2, TICKET, 20);
    unauthorized.source = GATEWAY.into();
    let unauthorized = inbox(&mut h, unauthorized, 2);
    assert!(matches!(
        h.run_failure(unauthorized, false),
        Err(HostError::PermissionDenied)
    ));
    h.fail_timer = true;
    assert!(matches!(
        h.run_failure(wake.clone(), false),
        Err(HostError::ResourceExhausted)
    ));
    assert!(h.staged.is_empty());
    assert!(Repository::new(&mut h).get_object(SLOT).unwrap().is_none());
    h.fail_timer = false;
    h.run(wake);
    let changed = inbox(&mut h, command(1, TICKET, 21), 3);
    assert!(matches!(
        h.run_failure(changed, false),
        Err(HostError::Conflict)
    ));
    assert_eq!(h.staged.len(), 1);
}

#[test]
fn code_ticket_inbox_keeps_original_authority_and_custody() {
    use coglet_factory::tickets::{Command, Envelope, Record, Request};
    let mut h = TestHost::new();
    configure(&mut h);
    let mut ticket = event("factory.ticket", 1, []);
    let envelope = Envelope {
        owner: ticket.source.clone(),
        ticket: TICKET.into(),
        command: Command::Submit {
            request: Request {
                target: ticket.source.clone(),
                base: "d".repeat(64),
                goal: "Build a candidate".into(),
                expires_at: 20,
            },
        },
    };
    ticket.payload = serde_json::from_value(serde_json::to_value(&envelope).unwrap()).unwrap();
    let wake = inbox(&mut h, ticket, 1);
    assert!(matches!(
        h.run_failure(wake.clone(), false),
        Err(HostError::InvalidArgument)
    ));
    Repository::new(&mut h)
        .create_object(&object(
            "factory-ticket-authority",
            "policy",
            "active",
            json!([envelope.owner]),
        ))
        .unwrap();
    h.run(wake.clone());
    h.run(wake);
    let record: Record =
        serde_json::from_str(h.logs[0].fields["record"].as_text().unwrap()).unwrap();
    let Command::Submit { request } = envelope.command else {
        unreachable!()
    };
    assert_eq!(record.request, request);
    assert_eq!(record.owner, envelope.owner);
    assert_eq!(record.state, "queued");
    assert!(record.completion.is_none());
    assert!(h.staged.is_empty());
    assert!(Repository::new(&mut h).get_object(SLOT).unwrap().is_none());
}
