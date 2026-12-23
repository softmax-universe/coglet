//! `spec/cogent-namespace.md`: the operator file and address resolution.
#![cfg(unix)]

use coglet_hub::cogent_router;
use coglet_runtime::{
    CogentMessages, MessageServices, MessageStore, MockEngine, RuntimeService, admit_manifest,
    cogent_namespace::{Address, AddressError, CogentNamespace},
    router_service,
};
use coglet_types::{
    mail_routing::ErlangMailTable,
    task_scope::{TaskBudget, TaskScopeRouter},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn id(n: u32) -> String {
    format!("coglet:{n:064x}")
}

fn member(path: &str, n: u32) -> Value {
    json!({"path": path, "coglet": id(n), "domains": ["task"]})
}

fn file(members: Vec<Value>) -> Value {
    json!({"name": "alice", "messages": ["task.submit", "build.run"], "members": members})
}

fn members() -> Vec<Value> {
    vec![
        member("speaker", 1),
        member("factory", 2),
        member("factory/builder", 3),
        member("factory/tester", 4),
        member("speaker/voice", 5),
    ]
}

/// A table that sends one domain to one child and names nothing else.
fn table(domain: &str, child: &str) -> String {
    format!("receive\n    {{{domain}, *}} -> worker(\"{child}\")\nend\n")
}

fn parse(bytes: &[u8]) -> Result<CogentNamespace, String> {
    // This runtime hosts coglets 1..=99.
    CogentNamespace::parse(bytes, |coglet| (1..=99).any(|n| coglet == id(n)))
}

fn with_children(count: u32) -> Value {
    let mut members = vec![member("factory", 1)];
    members.extend((0..count).map(|n| member(&format!("factory/w{n}"), n + 2)));
    file(members)
}

/// Run the real `--router-service` startup with `namespace` as its file. The
/// device identity is missing, so a valid file fails later, at identity load.
fn start(namespace: &Value) -> String {
    start_with(namespace, |_| {})
}

fn start_with(namespace: &Value, configure: impl FnOnce(&mut Value)) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cogent.json");
    std::fs::write(&path, namespace.to_string()).unwrap();
    let pin = json!({"grant_generation": 1, "delegation_generation": 1});
    let targets: serde_json::Map<String, Value> = (1..=5).map(|n| (id(n), pin.clone())).collect();
    let mut config = json!({
        "hub": "unused", "device": "unused", "hub_addr": "127.0.0.1:1",
        "authority_path": dir.path().join("authority.db"),
        "validator_path": dir.path().join("validator"),
        "wal_root": dir.path().join("wal"),
        "quarantine": dir.path().join("quarantine"),
        "catalog": {}, "grants": {}, "targets": targets,
        "cogent_namespace": path,
    });
    configure(&mut config);
    router_service::run_with_composition_bytes(&serde_json::to_vec(&config).unwrap(), None)
        .unwrap_err()
}

#[test]
fn invalid_files_stop_startup() {
    let valid = file(members());
    parse(valid.to_string().as_bytes()).unwrap();
    parse(with_children(64).to_string().as_bytes()).unwrap();
    let mut routed = valid.clone();
    routed["routes"] = json!(table("task", "factory"));
    parse(routed.to_string().as_bytes()).unwrap();

    let changed = |key: &str, value: Value| {
        let mut file = valid.clone();
        file[key] = value;
        file
    };
    let plus = |extra: Value| {
        let mut all = members();
        all.push(extra);
        file(all)
    };
    let invalid = [
        ("unknown field", changed("owner", json!("x"))),
        ("unparsable routes", changed("routes", json!("receive"))),
        (
            "routes to self",
            changed("routes", json!("receive _ -> self end")),
        ),
        (
            "routes to a child",
            changed("routes", json!(table("task", "factory/builder"))),
        ),
        (
            "routes an unlisted domain",
            changed("routes", json!(table("build", "factory"))),
        ),
        ("null routes", changed("routes", Value::Null)),
        (
            "unknown member field",
            plus(json!({"path": "memory", "coglet": id(9), "domains": [], "x": 1})),
        ),
        ("array member", plus(json!(["memory", id(9), []]))),
        ("duplicate name", plus(member("factory/builder", 9))),
        ("duplicate coglet", plus(member("memory", 1))),
        ("child without owner", plus(member("memory/index", 9))),
        ("third level", plus(member("factory/builder/x", 9))),
        ("bad name", plus(member("Memory", 9))),
        ("empty name", plus(member("factory/", 9))),
        ("long name", plus(member(&"a".repeat(33), 9))),
        ("not hosted", plus(member("memory", 100))),
        (
            "bad coglet ID",
            plus(json!({"path": "memory", "coglet": "coglet:ab", "domains": []})),
        ),
        (
            "bad domain",
            plus(json!({"path": "memory", "coglet": id(9), "domains": ["a.b"]})),
        ),
        ("too many children", with_children(65)),
        ("bad cogent name", changed("name", json!("al/ice"))),
        ("bad message name", changed("messages", json!(["task"]))),
        ("slow.route", changed("messages", json!(["slow.route"]))),
        (
            "reserved domain",
            changed("messages", json!(["runtime.done"])),
        ),
        ("host domain", changed("messages", json!(["llm.reply"]))),
        (
            "duplicate message",
            changed("messages", json!(["task.done", "task.done"])),
        ),
        (
            "expression action",
            changed("messages", json!(["expression.set_expression"])),
        ),
        (
            "expression read",
            changed("messages", json!(["expression.state"])),
        ),
        (
            "sim action",
            changed("messages", json!(["sim.gridbot_move"])),
        ),
        (
            "sim read",
            changed("messages", json!(["sim.cartpole_state"])),
        ),
    ];
    for (case, file) in &invalid {
        assert!(parse(file.to_string().as_bytes()).is_err(), "{case}");
    }
    let repeated = valid.to_string().replacen('{', r#"{"name":"alice","#, 1);
    assert!(parse(repeated.as_bytes()).is_err(), "duplicate field");

    for case in [&invalid[0].1, &invalid[2].1, &plus(member("memory", 100))] {
        let error = start(case);
        assert!(error.starts_with("cogent namespace: "), "{error}");
    }
    let error = start(&valid);
    assert!(!error.starts_with("cogent namespace: "), "{error}");

    // Only startup sees the configured extension catalogs.
    let raw = include_str!("../../coglet-runtime/examples/trusted-extension-catalog.json");
    let catalog = json!({"json": raw, "sha256": coglet_runtime::digest(raw.as_bytes())});
    let extension = changed("messages", json!(["task.submit", "game.move"]));
    let refused = "cogent namespace: message name \"game.move\" is an adapter operation";
    let pinned = |config: &mut Value| {
        config["targets"][id(5)]["trusted_extension_catalog"] = catalog.clone();
    };
    let dynamic = |config: &mut Value| {
        config["dynamic_targets"] = json!({
            "max_targets": 1, "provision_grant_generation": 1,
            "allowed_methods": ["hub.poll"], "trusted_extension_catalogs": [catalog],
        });
    };
    assert_eq!(start_with(&extension, pinned), refused);
    assert_eq!(start_with(&extension, dynamic), refused);
    let error = start_with(&valid, pinned);
    assert!(!error.starts_with("cogent namespace: "), "{error}");
}

#[test]
fn private_and_unknown_names_fail_identically() {
    let names = parse(file(members()).to_string().as_bytes()).unwrap();
    let (speaker, factory, builder, tester, voice) = (id(1), id(2), id(3), id(4), id(5));
    let found = |sender: &str, to: &str, coglet: &str| {
        assert_eq!(
            names.resolve(sender, to),
            Ok(Address::Member(coglet)),
            "{to}"
        );
    };
    let missing = |sender: &str, to: &str| {
        assert_eq!(
            names.resolve(sender, to),
            Err(AddressError::NotFound),
            "{to}"
        );
    };

    found(&factory, "builder", &builder);
    found(&speaker, "/factory", &factory);
    found(&builder, "/speaker", &speaker);
    found(&builder, "cog://alice/speaker", &speaker);
    for sender in [&factory, &tester] {
        found(sender, "/factory/builder", &builder);
        found(sender, "cog://alice/factory/builder", &builder);
    }
    assert_eq!(names.resolve(&speaker, "cog://alice"), Ok(Address::Cogent));

    // A private child and a name that does not exist give the same answer.
    for sender in [&speaker, &voice] {
        for prefix in ["/", "cog://alice/"] {
            let private = names.resolve(sender, &format!("{prefix}factory/builder"));
            let unknown = names.resolve(sender, &format!("{prefix}factory/nobody"));
            let no_owner = names.resolve(sender, &format!("{prefix}nobody/builder"));
            assert_eq!(private, Err(AddressError::NotFound));
            assert_eq!(private, unknown);
            assert_eq!(private, no_owner);
        }
    }
    // No search path: a bare name only ever means the sender's own child.
    missing(&speaker, "builder");
    missing(&speaker, "factory");
    missing(&builder, "tester");
    for to in ["", "/", "factory/builder", "cog://alice/", "/factory/"] {
        missing(&factory, to);
    }
    // A coglet outside the file belongs to no cogent.
    missing(&id(9), "/speaker");
    missing(&id(9), "cog://alice");

    for to in ["cog://bob", "cog://bob/speaker", "cog://"] {
        assert_eq!(
            names.resolve(&factory, to),
            Err(AddressError::Unavailable),
            "{to}"
        );
    }
    assert_eq!(
        names.resolve(&factory, &speaker),
        Ok(Address::ReplyCandidate(&speaker))
    );
    for (sender, to) in [(&factory, id(9)), (&id(9), speaker.clone())] {
        assert_eq!(
            names.resolve(sender, &to),
            Err(AddressError::PermissionDenied)
        );
    }
}

// Delivery (section C) over real `RuntimeService` journals.

const NOW: u64 = 1_000_000;
const LATE: u64 = 9_000_000;
const DEADLINE: u64 = 5_000_000;

fn base() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let cases = cases.as_array().unwrap();
    let case = cases.iter().find(|c| c["name"] == "no-effects").unwrap();
    case["steps"][0]["send"].clone()
}

/// The factory, coglet 2, is the one owner and may change its routes.
fn operations(n: u32) -> Vec<&'static str> {
    let mut all = vec!["task.submit", "build.run"];
    all.extend((n == 2).then_some("hub.routing"));
    all
}

fn coglet_setup(n: u32, subscriptions: &[&str]) -> Value {
    let mut setup = base();
    setup["manifest"]["id"] = json!(id(n));
    setup["manifest"]["subscriptions"] = json!(subscriptions);
    setup["manifest"]["required_capabilities"] = json!(operations(n));
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup
}

fn grants(n: u32) -> Value {
    json!({"coglet": id(n), "operations": operations(n), "resources": []})
}

fn hex32(n: u32) -> String {
    format!("{n:032x}")
}

fn send(n: u32, capability: &str, to: &str, correlation: u32) -> Value {
    json!({"id": hex32(n), "capability": capability, "args": {"to": to, "n": n},
        "deadline": DEADLINE, "correlation_id": hex32(correlation)})
}

fn submit(n: u32) -> Value {
    send(n, "task.submit", "/factory", n)
}

/// Speaker is coglet 1, factory 2 and memory 3. Each has its own journal.
struct World {
    dir: tempfile::TempDir,
    names: Value,
    router: Arc<dyn MessageStore>,
    services: MessageServices,
    subscriptions: &'static [&'static str],
    capacity: usize,
}

impl World {
    fn new() -> Self {
        Self::with(&["task.submit", "build.run"], 16)
    }

    fn with(subscriptions: &'static [&'static str], capacity: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let router = cogent_router::open(&dir.path().join("router.db")).unwrap();
        let names = file(vec![
            member("speaker", 1),
            member("factory", 2),
            member("memory", 3),
        ]);
        let mut world = Self {
            dir,
            names,
            router,
            services: Default::default(),
            subscriptions,
            capacity,
        };
        (1..=3).for_each(|n| world.open(n));
        world
    }

    fn messages(&self) -> CogentMessages {
        let names = parse(self.names.to_string().as_bytes()).unwrap();
        CogentMessages::new(names, self.router.clone()).unwrap()
    }

    fn wal(&self, n: u32) -> std::path::PathBuf {
        self.dir.path().join(n.to_string()).join("state.wal")
    }

    fn open(&mut self, n: u32) {
        std::fs::create_dir_all(self.wal(n).parent().unwrap()).unwrap();
        let setup = coglet_setup(n, self.subscriptions);
        let mut service = RuntimeService::open(&self.wal(n), &setup, self.capacity).unwrap();
        self.messages().bind(&mut service, &grants(n)).unwrap();
        self.services.insert(id(n), Arc::new(Mutex::new(service)));
    }

    fn close(&mut self, n: u32) {
        self.services.remove(&id(n));
    }

    fn service(&self, n: u32) -> std::sync::MutexGuard<'_, RuntimeService> {
        self.services[&id(n)].lock().unwrap()
    }

    fn step(&self, n: u32, calls: Vec<Value>) -> bool {
        let script = base();
        let mut context = script["inputs"].clone();
        let mut service = self.service(n);
        context["coglet"] = json!(id(n));
        context["grants"] = grants(n)["operations"].clone();
        context["logical_time"] = json!(service.state_snapshot().runtime_time.max(NOW));
        let mut script = script["guest_script"].clone();
        script["calls"] = json!(calls);
        let mut engine = MockEngine::new(script);
        service.run_next(&context, &mut engine).unwrap().is_some()
    }

    /// One committed step of coglet `n` that emits `actions`.
    fn emit(&self, n: u32, actions: Vec<Value>) {
        while self.step(n, vec![]) {}
        let tick = json!({"source": format!("surface:{}", "2".repeat(64)), "kind": "sensor.tick",
            "seq": 0, "logical_time": NOW, "payload": {}, "correlation_id": hex32(0)});
        self.service(n).enqueue(tick).unwrap();
        let calls = actions.into_iter().map(|mut action| {
            action["coglet"] = json!(id(n));
            json!({"op": "emit", "argument": action, "result": 0})
        });
        assert!(self.step(n, calls.collect()));
    }

    fn deliver(&self, now: u64) {
        self.messages().deliver(&self.services, &|_| Ok(now));
    }

    /// Every inbox row, after the coglet has consumed its wakes.
    fn inbox(&self, n: u32) -> Vec<Value> {
        while self.step(n, vec![]) {}
        let files = self.service(n).state_snapshot().files;
        let raw = files.get("/data/inbox.jsonl").map_or("", String::as_str);
        String::from_utf8(hex::decode(raw).unwrap())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// `succeeded` or the refusal code of each ended action of coglet `n`.
    fn ended(&self, n: u32) -> Vec<(String, String)> {
        let rows = self.inbox(n);
        let ended = rows.iter().filter_map(|row| {
            let event = &row["event"];
            let outcome = match event["kind"].as_str()? {
                "action.outcome" => &event["payload"]["status"],
                "runtime.action_rejected" => &event["payload"]["error"]["code"],
                _ => return None,
            };
            let action = event["payload"]["id"].as_str()?;
            Some((action.to_owned(), outcome.as_str()?.to_owned()))
        });
        ended.collect()
    }

    fn received(&self, n: u32) -> Vec<u64> {
        let rows = self.inbox(n);
        let messages = rows
            .iter()
            .filter(|row| !row["event"]["payload"]["n"].is_null());
        messages
            .map(|row| row["event"]["payload"]["n"].as_u64().unwrap())
            .collect()
    }
}

fn ended(action: u32, outcome: &str) -> (String, String) {
    (hex32(action), outcome.to_owned())
}

#[test]
fn a_listed_message_passes_admission_at_both_ends() {
    let world = World::new();
    let entry = world.messages().catalog_entry(&id(1));
    let manifest = &coglet_setup(1, &["task.submit"])["manifest"];
    admit_manifest(manifest, &json!([entry]), &grants(1)).unwrap();
    assert!(admit_manifest(manifest, &json!([]), &grants(1)).is_err());
    let mut ungranted = grants(1);
    ungranted["operations"] = json!([]);
    assert!(admit_manifest(manifest, &json!([entry]), &ungranted).is_err());

    world.emit(1, vec![submit(7), submit(8)]);
    world.deliver(NOW);
    world.deliver(NOW);
    let rows = world.inbox(2);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["sender"], id(1));
    let event = &rows[0]["event"];
    assert_eq!(event["source"], id(1));
    assert_eq!(event["kind"], "task.submit");
    assert_eq!(event["payload"], json!({"n": 7}));
    assert_eq!(event["correlation_id"], hex32(7));
    assert_eq!(event["logical_time"], NOW);
    assert!(event["seq"].as_u64() < rows[1]["event"]["seq"].as_u64());
    let records = world.service(2).records().to_vec();
    let actor = records.last().unwrap()["boundary"][0]["actor"].clone();
    assert_eq!(actor, world.router.actor());
    assert!(actor.as_str().unwrap().starts_with("hub:"));
    assert_eq!(
        world.ended(1),
        [ended(7, "succeeded"), ended(8, "succeeded")]
    );

    // No loops, and a name that does not resolve is not found.
    let looped = send(9, "task.submit", "/speaker", 9);
    let unknown = send(10, "task.submit", "/nobody", 10);
    world.emit(1, vec![looped, unknown]);
    world.deliver(NOW);
    assert_eq!(
        world.ended(1)[2..],
        [ended(9, "permission_denied"), ended(10, "not_found")]
    );
    assert!(world.received(1).is_empty());

    // A receiver that does not subscribe refuses the message.
    let deaf = World::with(&[], 16);
    deaf.emit(1, vec![submit(7)]);
    deaf.deliver(NOW);
    assert!(deaf.inbox(2).is_empty());
    assert_eq!(deaf.ended(1), [ended(7, "permission_denied")]);
}

#[test]
fn message_cannot_imitate_a_host_reply() {
    for name in [
        "llm.reply",
        "action.outcome",
        "runtime.inbox",
        "hub.receipt",
    ] {
        let mut names = file(members());
        names["messages"] = json!([name]);
        assert!(parse(names.to_string().as_bytes()).is_err(), "{name}");
    }
    // A name that is not listed is never the router's to deliver.
    let world = World::new();
    world.emit(1, vec![]);
    let unlisted = send(7, "task.done", "/factory", 7);
    let script = json!({"op": "emit", "argument": unlisted, "result": 2});
    let mut argument = script["argument"].clone();
    argument["coglet"] = json!(id(1));
    let tick = json!({"source": format!("surface:{}", "2".repeat(64)), "kind": "sensor.tick",
        "seq": 1, "logical_time": NOW, "payload": {}, "correlation_id": hex32(0)});
    world.service(1).enqueue(tick).unwrap();
    // Without a grant, `emit` returns permission denied and stages nothing.
    assert!(world.step(
        1,
        vec![json!({"op": "emit", "argument": argument, "result": 2})]
    ));
    world.deliver(NOW);
    assert!(world.inbox(2).is_empty());
    assert!(world.ended(1).is_empty());
}

/// Commits the audit row, or not, and then fails as a crash would.
struct Failing {
    inner: Arc<dyn MessageStore>,
    commit: bool,
}

impl MessageStore for Failing {
    fn actor(&self) -> &str {
        self.inner.actor()
    }
    fn receiver(&self, sender: &str, action: &str) -> Result<Option<String>, String> {
        self.inner.receiver(sender, action)
    }
    fn record(&self, sender: &str, action: &str, to: &str, receiver: &str) -> Result<(), String> {
        if self.commit {
            self.inner.record(sender, action, to, receiver)?;
        }
        Err("unavailable".into())
    }
    fn table(&self, owner: &str) -> Result<Option<String>, String> {
        self.inner.table(owner)
    }
    fn tables(&self) -> Result<Vec<(String, String)>, String> {
        self.inner.tables()
    }
    fn set_table(&self, owner: &str, source: &str, action: Option<&str>) -> Result<(), String> {
        self.inner.set_table(owner, source, action)?;
        Err("unavailable".into())
    }
}

#[test]
fn crash_after_each_commit_delivers_once_to_the_recorded_receiver() {
    let mut world = World::new();
    world.emit(1, vec![submit(7)]);
    let router = world.router.clone();
    for commit in [false, true] {
        world.router = Arc::new(Failing {
            inner: router.clone(),
            commit,
        });
        world.deliver(NOW);
        // Without an audit row, nothing is appended.
        assert!(world.inbox(2).is_empty());
        assert!(world.ended(1).is_empty());
    }
    world.router = router;

    // After the audit row the name moves, but the recorded receiver stays.
    world.names["members"] = json!([
        member("speaker", 1),
        member("factory", 3),
        member("memory", 2)
    ]);
    // Lose the sender's outcome: restore its journal from before delivery.
    world.close(1);
    let saved = world.dir.path().join("saved");
    let journal = world.wal(1).parent().unwrap().to_owned();
    copy(&journal, &saved);
    world.open(1);
    world.deliver(NOW);
    assert_eq!(world.ended(1), [ended(7, "succeeded")]);
    world.close(1);
    std::fs::remove_dir_all(&journal).unwrap();
    copy(&saved, &journal);
    world.open(1);
    world.deliver(NOW);
    assert_eq!(world.ended(1), [ended(7, "succeeded")]);
    assert_eq!(world.received(2), [7]);
    assert!(world.received(3).is_empty());
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

#[test]
fn a_delivered_message_is_never_reported_expired() {
    let mut world = World::new();
    world.emit(1, vec![submit(7)]);
    world.close(1);
    let journal = world.wal(1).parent().unwrap().to_owned();
    let saved = world.dir.path().join("saved");
    copy(&journal, &saved);
    world.open(1);
    world.deliver(NOW);
    world.close(1);
    std::fs::remove_dir_all(&journal).unwrap();
    copy(&saved, &journal);
    world.open(1);

    // While the receiver's inbox cannot be read, the message stays pending.
    world.close(2);
    world.deliver(LATE);
    assert!(world.ended(1).is_empty());
    world.open(2);
    world.deliver(LATE);
    assert_eq!(world.ended(1), [ended(7, "succeeded")]);
    assert_eq!(world.received(2), [7]);
}

#[test]
fn full_receiver_blocks_only_its_own_messages() {
    let world = World::with(&["task.submit", "build.run"], 1);
    let other = send(9, "build.run", "/memory", 9);
    world.emit(1, vec![submit(7), submit(8), other]);
    world.deliver(NOW);
    // The factory's queue now holds message 7, so 8 waits behind it.
    assert_eq!(world.ended(1), [ended(7, "succeeded")]);
    world.deliver(NOW);
    assert_eq!(
        world.ended(1),
        [ended(7, "succeeded"), ended(9, "succeeded")]
    );
    assert_eq!(world.received(3), [9]);

    world.emit(2, vec![]);
    let tick = json!({"source": format!("surface:{}", "2".repeat(64)), "kind": "sensor.tick",
        "seq": 1, "logical_time": NOW, "payload": {}, "correlation_id": hex32(0)});
    world.service(2).enqueue(tick).unwrap();
    world.deliver(LATE);
    assert_eq!(world.ended(1).last(), Some(&ended(8, "deadline_exceeded")));
    assert_eq!(world.received(2), [7]);
}

#[test]
fn id_is_accepted_only_for_a_matching_reply_between_current_members() {
    let mut world = World::new();
    world.emit(1, vec![submit(7)]);
    world.deliver(NOW);
    let reply = |n, correlation| send(n, "task.submit", &id(1), correlation);
    world.emit(2, vec![reply(20, 7), reply(21, 8)]);
    world.emit(3, vec![reply(30, 7)]);
    world.deliver(NOW);
    assert_eq!(world.received(1), [20]);
    assert_eq!(
        world.ended(2),
        [ended(20, "succeeded"), ended(21, "permission_denied")]
    );
    assert_eq!(world.ended(3), [ended(30, "permission_denied")]);

    // A restart retries a reply after its target left the file.
    world.emit(2, vec![reply(22, 7)]);
    let router = world.router.clone();
    world.router = Arc::new(Failing {
        inner: router.clone(),
        commit: true,
    });
    world.deliver(NOW);
    world.router = router;
    world.names["members"] = json!([member("factory", 2), member("memory", 3)]);
    world.deliver(NOW);
    assert_eq!(world.ended(2).last(), Some(&ended(22, "permission_denied")));
    assert_eq!(world.received(1), [20]);
}

#[test]
fn scoped_sender_is_refused() {
    let world = World::new();
    world.emit(1, vec![submit(7)]);
    let mut scopes = TaskScopeRouter::<()>::new(1).unwrap();
    let budget = TaskBudget {
        max_calls: 1,
        max_tokens: 1,
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let (_, scope) = scopes
        .root(id(1), ["task".to_owned()].into(), budget, 1)
        .unwrap();
    world.service(1).attach_task_scope(scope).unwrap();
    world.deliver(NOW);
    assert_eq!(world.ended(1), [ended(7, "permission_denied")]);
    assert!(world.inbox(2).is_empty());
}

/// The host opens its router record before it contacts the router hub, and
/// delivery itself has no hub to reach.
#[test]
fn messages_flow_while_the_remote_hub_is_unreachable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let identity = dir.path().join("identity");
    let key = iroh::SecretKey::from_bytes(&[7; 32]);
    std::fs::write(&identity, key.to_bytes()).unwrap();
    std::fs::set_permissions(&identity, std::fs::Permissions::from_mode(0o600)).unwrap();
    let validator = dir.path().join("validator");
    std::fs::write(&validator, "").unwrap();
    let names = dir.path().join("cogent.json");
    std::fs::write(&names, file(vec![]).to_string()).unwrap();
    let config = json!({
        "hub": iroh::SecretKey::from_bytes(&[8; 32]).public().to_string(),
        "device": key.public().to_string(), "identity_path": identity,
        "hub_addr": "127.0.0.1:1", "authority_path": dir.path().join("authority.db"),
        "validator_path": validator, "wal_root": dir.path().join("wal"),
        "quarantine": dir.path().join("quarantine"), "catalog": [], "grants": {},
        "targets": {}, "cogent_namespace": names,
    });
    let path = dir.path().join("config.json");
    std::fs::write(&path, config.to_string()).unwrap();
    let error =
        router_service::run_with_message_router(path.to_str().unwrap(), cogent_router::open)
            .unwrap_err();
    assert!(dir.path().join("cogent-router.db").is_file(), "{error}");

    let world = World::new();
    world.emit(1, vec![submit(7)]);
    world.deliver(NOW);
    assert_eq!(world.received(2), [7]);
}

// Route tables (section D).

/// Speaker 1, factory 2 with builder 4 and tester 5, and memory 3.
fn team(routes: &str) -> World {
    let mut world = World::new();
    let mut names = file(vec![
        member("speaker", 1),
        member("factory", 2),
        member("memory", 3),
        member("factory/builder", 4),
        member("factory/tester", 5),
    ]);
    names["routes"] = json!(routes);
    world.names = names;
    (1..=5).for_each(|n| world.close(n));
    (1..=5).for_each(|n| world.open(n));
    world
}

/// A message without `to`.
fn unaddressed(n: u32) -> Value {
    let mut action = send(n, "task.submit", "", n);
    action["args"].as_object_mut().unwrap().remove("to");
    action
}

fn reroute(n: u32, base_revision: &str, source: &str) -> Value {
    json!({"id": hex32(n), "capability": "hub.routing", "deadline": DEADLINE,
        "correlation_id": hex32(n),
        "args": {"base_revision": base_revision, "source": source}})
}

fn revision(source: &str) -> String {
    let table = ErlangMailTable::parse(source).unwrap();
    coglet_runtime::digest(&table.canonical_bytes())
}

fn keep() -> String {
    revision("receive Msg -> self end")
}

/// The payload of the last outcome or rejection that coglet `n` received.
fn last_receipt(world: &World, n: u32) -> Value {
    let rows = world.inbox(n);
    let receipt = rows.iter().rev().find(|row| {
        let kind = row["event"]["kind"].as_str().unwrap();
        matches!(kind, "action.outcome" | "runtime.action_rejected")
    });
    receipt.unwrap()["event"]["payload"].clone()
}

#[test]
fn addressed_and_routed_messages_have_identical_inbox_rows() {
    let routes = table("task", "factory");
    let rows = |action: Value| {
        let world = team(&routes);
        world.emit(1, vec![action]);
        world.deliver(NOW);
        assert_eq!(world.ended(1), [ended(7, "succeeded")]);
        world
            .inbox(2)
            .into_iter()
            .map(|mut row| {
                // The sender's place in its dispatch order is the same too.
                assert!(row["event"]["seq"].is_u64());
                row.as_object_mut().unwrap().remove("index");
                row
            })
            .collect::<Vec<_>>()
    };
    let addressed = rows(send(7, "task.submit", "/factory", 7));
    assert_eq!(addressed.len(), 1);
    assert_eq!(rows(send(7, "task.submit", "cog://alice", 7)), addressed);
    assert_eq!(rows(unaddressed(7)), addressed);

    // No clause, or no table, leaves a message for the cogent without a receiver.
    let world = team(&routes);
    world.emit(1, vec![send(8, "build.run", "cog://alice", 8)]);
    world.deliver(NOW);
    assert_eq!(world.ended(1), [ended(8, "not_found")]);
    let world = World::new();
    world.emit(1, vec![unaddressed(9)]);
    world.deliver(NOW);
    assert_eq!(world.ended(1), [ended(9, "not_found")]);
}

#[test]
fn owner_rewires_its_children_and_recovers_from_conflict() {
    let mut world = team(&table("task", "factory"));
    // Only an owner's `hub.routing` is known without an adapter catalog.
    let manifest = &coglet_setup(2, &[])["manifest"];
    let admit = |coglet| {
        let catalog = json!([world.messages().catalog_entry(&id(coglet))]);
        admit_manifest(manifest, &catalog, &grants(2))
    };
    admit(2).unwrap();
    assert!(admit(3).is_err());
    let (builder, tester) = (table("task", "builder"), table("task", "tester"));
    // The change takes its place in emit order among the owner's messages.
    let own = |n| send(n, "task.submit", "/factory", n);
    world.emit(
        2,
        vec![
            reroute(10, &keep(), &builder),
            own(11),
            send(12, "task.submit", "builder", 12),
        ],
    );
    world.deliver(NOW);
    assert_eq!(
        world.ended(2),
        [
            ended(10, "succeeded"),
            ended(11, "succeeded"),
            ended(12, "succeeded")
        ]
    );
    assert_eq!(world.received(4), [11, 12]);
    // One pass through the table, from outside and from a child without `to`.
    world.emit(1, vec![submit(13)]);
    world.emit(5, vec![unaddressed(14)]);
    world.deliver(NOW);
    assert_eq!(world.received(4), [11, 12, 13, 14]);
    assert!(world.received(2).is_empty());

    // A stale revision answers with where the table stands.
    world.emit(2, vec![reroute(20, &keep(), &tester)]);
    world.deliver(NOW);
    let error = &last_receipt(&world, 2)["error"];
    assert_eq!(error["code"], "conflict");
    assert_eq!(error["details"]["revision"], revision(&builder));
    assert_eq!(
        error["details"]["source"],
        ErlangMailTable::parse(&builder)
            .unwrap()
            .to_canonical_erlang()
    );

    // Only names of its own children, and only domains the file lists.
    let current = revision(&builder);
    let raw = table("task", &id(4));
    let refused = [
        (21, raw.as_str(), "invalid_argument"),
        (22, &table("task", "speaker"), "invalid_argument"),
        (23, &table("build", "tester"), "permission_denied"),
        (
            24,
            "receive _ -> worker(\"tester\") end",
            "permission_denied",
        ),
    ];
    for (n, source, code) in refused {
        world.emit(2, vec![reroute(n, &current, source)]);
        world.deliver(NOW);
        assert_eq!(world.ended(2).last(), Some(&ended(n, code)), "{source}");
    }

    // The table commits, the outcome is lost, and the retry only reports it.
    world.emit(2, vec![reroute(25, &current, &tester)]);
    let router = world.router.clone();
    world.router = Arc::new(Failing {
        inner: router.clone(),
        commit: true,
    });
    world.deliver(NOW);
    world.router = router;
    world.deliver(NOW);
    assert_eq!(world.ended(2).last(), Some(&ended(25, "succeeded")));
    assert_eq!(
        last_receipt(&world, 2)["result"]["revision"],
        revision(&tester)
    );
    world.emit(1, vec![submit(26)]);
    world.deliver(NOW);
    assert_eq!(world.received(5), [26]);

    // A restart without the domain turns the clause into `self` for good.
    world.names["members"][4]["domains"] = json!([]);
    world.messages();
    let kept = "receive {task, *} -> self end";
    assert_eq!(
        world.router.table(&id(2)).unwrap().map(|s| revision(&s)),
        Some(revision(kept))
    );
    world.names["members"][4]["domains"] = json!(["task"]);
    world.emit(1, vec![submit(27)]);
    world.deliver(NOW);
    assert_eq!(world.received(2), [27]);
    assert_eq!(world.received(5), [26]);
}

#[test]
fn routing_back_to_the_sender_is_refused() {
    let world = team(&table("task", "factory"));
    world.emit(2, vec![reroute(10, &keep(), &table("task", "builder"))]);
    world.deliver(NOW);
    // Back through the owner's table, addressed or not, and through the cogent's.
    world.emit(
        4,
        vec![unaddressed(11), send(12, "task.submit", "/factory", 12)],
    );
    world.deliver(NOW);
    assert_eq!(
        world.ended(4),
        [
            ended(11, "permission_denied"),
            ended(12, "permission_denied")
        ]
    );
    assert!(world.received(4).is_empty());
    let world = team(&table("task", "speaker"));
    world.emit(
        1,
        vec![unaddressed(13), send(14, "task.submit", "cog://alice", 14)],
    );
    world.deliver(NOW);
    assert_eq!(
        world.ended(1),
        [
            ended(13, "permission_denied"),
            ended(14, "permission_denied")
        ]
    );
    assert!(world.received(1).is_empty());
}
