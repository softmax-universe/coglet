//! Real signed install + Session + optional private Surface ingress + DB/WAL.
use super::*;
use coglet_db::{Catalog, Database};
#[path = "database_fixture.rs"]
#[allow(dead_code)]
mod database_fixture;
#[cfg(feature = "private-ownership-foundation")]
use coglet_runtime::SurfaceBinding;
use coglet_runtime::{ReceiverDatabase, SurfaceSession};

fn catalog() -> Catalog {
    Catalog::approve_typed(vec![database_fixture::put()]).unwrap()
}
fn code() -> Vec<u8> {
    let request = coglet_runtime::cbor(
        &json!({"operation":"statement","statement":"put","mode":"write",
        "params":["row01","value"],"max_rows":64,"max_bytes":65536}),
    )
    .unwrap();
    let data = request
        .iter()
        .map(|b| format!("\\{b:02x}"))
        .collect::<String>();
    wat::parse_str(format!(
        r#"(module
      (import "coglet_v0" "db" (func $db (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 3 3)
      (data (i32.const 1024) "{data}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 160000)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 1024 i32.const {} i32.const 65536 i32.const 65540 call $db
        if unreachable end i32.const 0))"#,
        request.len()
    ))
    .unwrap()
}

fn receiver(db: Database, manifest: &Value) -> ReceiverDatabase {
    let cat = catalog();
    let code = code();
    let pin = database_fixture::pins(&db, &cat, coglet_runtime::digest(&code));
    ReceiverDatabase::new(
        coglet_engine_wamr::Wamr::interpreter().allow_db(),
        code,
        manifest.clone(),
        pin,
        db,
        cat,
    )
    .unwrap()
}
#[derive(Clone, Copy)]
enum Constructor {
    Original,
    TrustedLocal,
}

async fn open_receiver(env: &mut Env, db: Database, manifest: &Value, constructor: Constructor) {
    open_composed(env, receiver(db, manifest), constructor).await;
}
async fn open_composed(env: &mut Env, selected: ReceiverDatabase, constructor: Constructor) {
    if env.handler.is_some() {
        env.retire_handler().await;
    }
    let handler = match constructor {
        Constructor::Original => DeviceHandler::new_with_databases(
            env.config.clone(),
            Authority::open(&env.authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            vec![selected],
        ),
        Constructor::TrustedLocal => DeviceHandler::new_with_receiver_collaborators(
            env.config.clone(),
            Authority::open(&env.authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            Vec::new(),
            BTreeMap::new(),
            coglet_runtime::router_service::ReceiverCollaborators {
                databases: vec![selected],
                #[cfg(feature = "private-ownership-foundation")]
                publication: None,
            },
        ),
    }
    .unwrap();
    env.serve = tokio::spawn(serve(env.device_session.clone(), handler.clone()));
    env.handler = Some(handler);
}
fn manifest(target: &str) -> Value {
    json!({"version":"1.1","id":target,"subscriptions":[],
        "required_capabilities":["db.read","db.write"],"exclusive_outputs":[],
        "database":{"schema_min":1,"schema_max":1,"catalog_hash":catalog().digest().unwrap()},
        "budgets":{"compute":1_000_000,"compute_mode":native_compute_mode(),"memory_pages":3,
            "wall_time_us":30_000_000,"max_events":1,"host_bytes":1_000_000}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authenticated_database_manage_step_applied_receipt_retry_and_reopen() {
    scenario(true, false, Constructor::Original).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authenticated_database_manage_step_absent_ticket() {
    scenario(false, false, Constructor::Original).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authenticated_database_manage_step_marker_present_recovery_without_guest() {
    scenario(true, true, Constructor::Original).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trusted_local_database_manage_step_applied_receipt_retry_and_reopen() {
    scenario(true, false, Constructor::TrustedLocal).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trusted_local_database_manage_step_absent_ticket() {
    scenario(false, false, Constructor::TrustedLocal).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trusted_local_database_marker_recovery_rejects_conflicts_before_wal_mutation() {
    scenario(true, true, Constructor::TrustedLocal).await;
}
async fn scenario(ticketed: bool, held: bool, constructor: Constructor) {
    let mut env = Env::new(
        if held {
            186
        } else if ticketed {
            184
        } else {
            185
        },
        Options {
            manage: true,
            delegation_methods: vec![
                "manage.patch",
                "hub.install",
                "hub.start",
                "hub.stop",
                "hub.status",
                "hub.receipt",
                "manage.pause",
                "manage.step",
                "manage.read",
            ],
            ..Options::default()
        },
    )
    .await
    .unwrap();
    env.config.grants["operations"] = json!(["db.read", "db.write"]);
    let authority = Authority::open(&env.authority_path).unwrap();
    for (actor, ticket) in [
        (&env.actor, None),
        (&env.actor, Some(OTHER_TICKET)),
        (&env.other_actor, Some(TICKET)),
    ] {
        for method in [
            "manage.patch",
            "hub.install",
            "manage.pause",
            "manage.step",
            "hub.receipt",
        ] {
            authority
                .provision_scope(
                    env.hub.id(),
                    &Scope {
                        actor: actor.clone(),
                        ticket: ticket.map(str::to_owned),
                    },
                    &Grant {
                        method: method.into(),
                        target: Some(env.coglet.clone()),
                        expires: T0 + 100_000,
                        generation: GRANT_GEN,
                    },
                )
                .unwrap();
        }
    }
    drop(authority);
    #[allow(unused_mut)]
    let mut manifest = manifest(&env.coglet);
    #[cfg(feature = "private-ownership-foundation")]
    {
        manifest["subscriptions"] = json!(["mail.snapshot"]);
        env.config.grants["operations"] = json!(["db.read", "db.write", "mail.snapshot"]);
        let raw = serde_json::to_string(&json!({"version":1,"namespace":"mail","entries":{"mail.store":[]},
            "schemas":{"https://example.invalid/mail#snapshot":"snapshot"},
            "operations":{"mail.snapshot":{"entry":"mail.store","direction":"event",
                "input":"https://example.invalid/mail#snapshot","resources":[],"single_owner":true}},
            "rules":{"snapshot":{"op":"record","fields":[{"name":"value","optional":false,
                "type":{"op":"primitive","name":"tstr"}}]}}})).unwrap();
        env.config
            .targets
            .get_mut(&env.coglet)
            .unwrap()
            .trusted_extension_catalog = Some(coglet_runtime::TrustedExtensionCatalogPin {
            additional: vec![],
            sha256: coglet_runtime::digest(raw.as_bytes()),
            json: raw,
        });
        env.config.catalog = json!([{"name":"mail.store","events":["mail.snapshot"],"reads":[],"actions":[],"exclusive":[]}]);
    }
    let dbroot = env.root.join("database");
    std::fs::create_dir(&dbroot).unwrap();
    let dbroot = std::fs::canonicalize(dbroot).unwrap();
    let db = Database::open(&dbroot, &env.coglet).unwrap();
    let observer = rusqlite::Connection::open(db.path()).unwrap();
    observer.execute_batch("CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL); PRAGMA user_version=1;").unwrap();
    // Generic ABI 1.1 admission remains refused even with valid DB grants.
    assert!(
        coglet_runtime::admit_manifest(&manifest, &env.config.catalog, &env.config.grants)
            .unwrap_err()
            .contains("authenticated Database/Catalog")
    );
    if held {
        let cat = catalog();
        let wasm = code();
        let approved = database_fixture::pins(&db, &cat, coglet_runtime::digest(&wasm));
        let selected = ReceiverDatabase::new(
            LatchEngine(env.config.kill_switch.clone().unwrap()),
            wasm,
            manifest.clone(),
            approved,
            db,
            cat,
        )
        .unwrap();
        open_composed(&mut env, selected, constructor).await;
    } else {
        open_receiver(&mut env, db, &manifest, constructor).await;
    }
    let bundle = env.bundle_code(1, None, &[], &code(), &manifest);
    let pushed = env.push(&bundle).await;
    applied(&pushed);
    let delegation = env.delegation();
    let installed = env.install(&bundle.initial, &delegation).await;
    applied(&installed);
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap()
            .lock()
            .unwrap()
            .enable_native(coglet_runtime::NativeSchedule {
                trace_id: "5".repeat(32),
                seed: 1,
                runtime_bytes: 8_388_608,
                stack_bytes: 65_536
            })
            .unwrap_err(),
        "database targets require DatabaseStep execution"
    );
    let start = env.simple("hub.start").await;
    assert_eq!(start["error"]["code"], "permission_denied", "{start}");
    if held {
        // Keep the same approved executable but change the authenticated code
        // tree. Recovery must use this revision, not root initial_setup.
        let patched = env.bundle_code(
            2,
            Some(&bundle.tip),
            &[("note.txt", b"patched")],
            &code(),
            &manifest,
        );
        applied(&env.push(&patched).await);
    }
    let paused = env.simple("manage.pause").await;
    assert!(
        matches!(
            paused["result"]["state"].as_str(),
            Some("queued" | "applied")
        ),
        "{paused}"
    );
    env.handler
        .as_ref()
        .unwrap()
        .drain_receiver(&env.coglet)
        .await
        .unwrap();
    #[cfg(feature = "private-ownership-foundation")]
    {
        let source = format!("surface:{}", "b".repeat(64));
        let handler = env.handler.as_ref().unwrap();
        handler
            .provision_private_owner(
                &env.coglet,
                &source,
                vec!["mail.snapshot".into()],
                [env.actor.clone()].into(),
            )
            .await
            .unwrap();
        let service = handler.share_service(&env.coglet).unwrap();
        let mut surface = SurfaceSession::with_service(
            SurfaceBinding::new(source.clone(), vec![env.coglet.clone()]).unwrap(),
            service,
        )
        .unwrap();
        for (typ, body) in [
            (
                "hello",
                json!({"surface":source,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"e1".repeat(16)}),
            ),
            (
                "capabilities",
                json!({"revision":1,"clock":1000,"entries":[{"name":"mail.store","events":["mail.snapshot"],"reads":[],"actions":[],"exclusive":[],"schemas":{"mail.snapshot":"https://example.invalid/mail#snapshot"}}],"correlation_id":"e2".repeat(16)}),
            ),
            (
                "grants",
                json!({"epoch":900,"entries":[{"coglet":env.coglet,"operations":["mail.snapshot"],"resources":[],"expires":100_000_000}],"correlation_id":"e3".repeat(16)}),
            ),
            (
                "event",
                json!({"source":source,"kind":"mail.snapshot","seq":1,"logical_time":1201,"payload":{"value":"private"},"correlation_id":"e4".repeat(16)}),
            ),
        ] {
            assert_eq!(
                surface.send(
                    &coglet_runtime::cbor(&json!({"type":typ,"body":body})).unwrap(),
                    100
                ),
                0,
                "{typ}"
            );
        }
        // Keep the original negotiated session alive through native delivery.
        run_and_check(
            &mut env,
            &manifest,
            &observer,
            Some(surface),
            ticketed,
            held,
            constructor,
        )
        .await;
    }
    #[cfg(not(feature = "private-ownership-foundation"))]
    run_and_check(
        &mut env,
        &manifest,
        &observer,
        None,
        ticketed,
        held,
        constructor,
    )
    .await;
}
async fn run_and_check(
    env: &mut Env,
    manifest: &Value,
    observer: &rusqlite::Connection,
    mut surface: Option<SurfaceSession>,
    ticketed: bool,
    held: bool,
    constructor: Constructor,
) {
    let mut step = env.request("manage.step", json!({}));
    if !ticketed {
        step["context"].as_object_mut().unwrap().remove("ticket");
    }
    let initial = env.call(step.clone()).await;
    if held {
        // Either this request or the handler's retry driver runs the queued
        // step first. The identical retry always finds the attempt already
        // held, which is what the request sees when the driver won. Both must
        // answer alike, return no result, and leave publication held below.
        let latched = std::fs::read(env.config.kill_switch.as_ref().unwrap()).unwrap();
        assert_eq!(latched, b"{\"latched\":true}", "{initial}");
        let found_held = env.call(step.clone()).await;
        for reply in [&initial, &found_held] {
            assert_eq!(reply["error"]["code"], "unavailable", "{reply}");
            assert_eq!(reply["error"]["retryable"], true, "{reply}");
            assert!(reply.get("result").is_none());
        }
    } else {
        assert_eq!(initial["type"], "reply", "{initial}");
    }
    let drained = env
        .handler
        .as_ref()
        .unwrap()
        .drain_receiver(&env.coglet)
        .await;
    if held {
        assert!(drained.is_err(), "latched publication must stay held");
        assert_eq!(
            observer
                .query_row("SELECT count(*) FROM objects", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(surface.take());
        let wal = env.retire_handler().await;
        let store = coglet_runtime::DurableStore::open_completed(&wal).unwrap();
        assert!(
            store.records().is_empty(),
            "DB marker committed but journal publication held"
        );
        assert!(!store.state().unwrap()["runtime"]["unresolved_attempt"].is_null());
        drop(store);
        std::fs::write(
            env.config.kill_switch.as_ref().unwrap(),
            b"{\"latched\":false}",
        )
        .unwrap();
        if matches!(constructor, Constructor::TrustedLocal) {
            reject_conflicts_before_recovery(env, manifest, &wal);
        }
        let db = Database::open_existing(
            &std::fs::canonicalize(env.root.join("database")).unwrap(),
            &env.coglet,
        )
        .unwrap();
        open_receiver(env, db, manifest, constructor).await;
        env.handler
            .as_ref()
            .unwrap()
            .drain_receiver(&env.coglet)
            .await
            .unwrap();
    } else {
        drained.unwrap();
    }
    let done = env.call(step.clone()).await;
    assert_eq!(done["result"]["receipt"]["state"], "applied", "{done}");
    let mut receipt = env.request(
        "hub.receipt",
        json!({"operation_id":step["correlation_id"]}),
    );
    if !ticketed {
        receipt["context"].as_object_mut().unwrap().remove("ticket");
    }
    let retained = env.call(receipt.clone()).await;
    #[cfg(feature = "private-ownership-foundation")]
    for (actor, ticket) in [
        (&env.other_actor, Some(TICKET)),
        (&env.actor, Some(OTHER_TICKET)),
    ] {
        for original in [&step, &receipt] {
            let mut foreign = original.clone();
            foreign["context"] = json!({"actor":actor,"ticket":ticket.unwrap()});
            let refused = env.call(foreign).await;
            assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
            assert!(refused.get("result").is_none());
        }
    }
    assert_eq!(retained["result"], done["result"]["receipt"], "{retained}");
    assert_eq!(
        observer
            .query_row("SELECT value FROM objects WHERE id='row01'", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
        "value"
    );
    let service = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let (wal, before) = {
        let wal = env
            .config
            .wal_root
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        (wal.clone(), std::fs::read(wal).unwrap())
    };
    assert_eq!(env.call(step.clone()).await, done);
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        before,
        "retry must not append WAL or rerun DB insert"
    );
    drop(surface);
    drop(service);
    env.retire_handler().await;
    let store = coglet_runtime::DurableStore::open_completed(&wal).unwrap();
    assert_eq!(store.records().len(), 1);
    assert!(store.records()[0]["usage"]["compute"].as_u64().unwrap() > 0);
    let op =
        &store.state().unwrap()["receiver"]["operations"][step["correlation_id"].as_str().unwrap()];
    assert_eq!(op["receipt"]["state"], "applied");
    #[cfg(feature = "private-ownership-foundation")]
    assert!(
        !op["private_completion"].is_null(),
        "real DB completion must retain private custody: {op}"
    );
    drop(store);
    let db = Database::open_existing(
        &std::fs::canonicalize(env.root.join("database")).unwrap(),
        &env.coglet,
    )
    .unwrap();
    open_receiver(env, db, manifest, constructor).await;
    let again = env.call(receipt).await;
    assert_eq!(again, retained);
    assert_eq!(env.call(step).await, done);
    assert_eq!(
        observer
            .query_row("SELECT count(*) FROM objects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
// Both refusals are checked against the original, nonempty unresolved WAL,
// after its old owner retires and before any valid recovery constructor runs.
fn reject_conflicts_before_recovery(env: &Env, manifest: &Value, wal: &std::path::Path) {
    struct DenyWork;
    impl coglet_runtime::RuntimeEntryAuthority for DenyWork {
        fn with_current(
            &self,
            _: &str,
            _: &mut coglet_runtime::RuntimeEntryApply<'_>,
        ) -> coglet_runtime::Result<()> {
            panic!("invalid DB/Work composition must not enter Work authority")
        }
    }
    let root = std::fs::canonicalize(env.root.join("database")).unwrap();
    let before = std::fs::read(wal).unwrap();
    assert!(!before.is_empty());
    for duplicate in [true, false] {
        let mut databases = vec![receiver(
            Database::open_existing(&root, &env.coglet).unwrap(),
            manifest,
        )];
        let mut providers: BTreeMap<String, Arc<dyn coglet_runtime::RuntimeEntryAuthority>> =
            BTreeMap::new();
        let duplicate_root = tempfile::tempdir().unwrap();
        if duplicate {
            // A second valid collaborator for the same target needs its own
            // fixture root: the original Database correctly refuses two owners.
            let db = Database::open(
                &std::fs::canonicalize(duplicate_root.path()).unwrap(),
                &env.coglet,
            )
            .unwrap();
            rusqlite::Connection::open(db.path())
                .unwrap()
                .execute_batch("CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL); PRAGMA user_version=1;")
                .unwrap();
            databases.push(receiver(db, manifest));
        } else {
            providers.insert(env.coglet.clone(), Arc::new(DenyWork));
        }
        let result = DeviceHandler::new_with_receiver_collaborators(
            env.config.clone(),
            Authority::open(&env.authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            Vec::new(),
            providers,
            coglet_runtime::router_service::ReceiverCollaborators {
                databases,
                #[cfg(feature = "private-ownership-foundation")]
                publication: None,
            },
        );
        assert_eq!(
            result
                .err()
                .expect("conflicting receiver selection must fail"),
            "invalid database receiver selection",
            "duplicate DB selection: {duplicate}"
        );
        assert_eq!(
            std::fs::read(wal).unwrap(),
            before,
            "rejected composition must not mutate the original WAL; duplicate: {duplicate}"
        );
        let store = coglet_runtime::DurableStore::open_completed(wal).unwrap();
        assert!(store.records().is_empty());
        assert!(!store.state().unwrap()["runtime"]["unresolved_attempt"].is_null());
    }
}

#[test]
fn database_receiver_rejects_mismatched_approved_pins() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let owner = format!("coglet:{}", "a".repeat(64));
    let db = Database::open(&canonical, &owner).unwrap();
    let observer = rusqlite::Connection::open(db.path()).unwrap();
    observer.execute_batch("CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL); PRAGMA user_version=1;").unwrap();
    let cat = catalog();
    let code = code();
    let original = database_fixture::pins(&db, &cat, coglet_runtime::digest(&code));
    let manifest = manifest(&owner);
    drop(db);
    for field in [
        "code",
        "schema",
        "schema_version",
        "catalog",
        "version",
        "owner",
    ] {
        let mut pin = original.clone();
        let mut m = manifest.clone();
        match field {
            "code" => pin.code_hash = "0".repeat(64),
            "schema" => pin.schema_hash = "0".repeat(64),
            "schema_version" => pin.schema_version += 1,
            "catalog" => pin.catalog_hash = "0".repeat(64),
            "version" => m["version"] = json!("1.0"),
            "owner" => m["id"] = json!(format!("coglet:{}", "b".repeat(64))),
            _ => unreachable!(),
        }
        let db = Database::open_existing(&canonical, &owner).unwrap();
        assert!(
            ReceiverDatabase::new(
                coglet_engine_wamr::Wamr::interpreter().allow_db(),
                code.clone(),
                m,
                pin,
                db,
                catalog()
            )
            .is_err(),
            "{field}"
        );
    }
}
// Test-local cut AFTER the actual compiled guest returns; no fake receipt or DB decision.
struct LatchEngine(PathBuf);
struct LatchInstance(coglet_engine_wamr::WamrInstance, PathBuf);
impl coglet_engine::Engine for LatchEngine {
    type Module = coglet_engine_wamr::Module;
    type Instance = LatchInstance;
    fn metadata(&self) -> coglet_engine::Metadata {
        coglet_engine::Engine::metadata(&coglet_engine_wamr::Wamr::interpreter().allow_db())
    }
    fn load(
        &self,
        code: &[u8],
        limits: &coglet_engine::Limits,
    ) -> coglet_engine::Result<Self::Module> {
        coglet_engine::Engine::load(
            &coglet_engine_wamr::Wamr::interpreter().allow_db(),
            code,
            limits,
        )
    }
    fn instantiate(
        &self,
        module: &Self::Module,
        limits: coglet_engine::Limits,
    ) -> coglet_engine::Result<Self::Instance> {
        Ok(LatchInstance(
            coglet_engine::Engine::instantiate(
                &coglet_engine_wamr::Wamr::interpreter().allow_db(),
                module,
                limits,
            )?,
            self.0.clone(),
        ))
    }
}
impl coglet_engine::Instance for LatchInstance {
    fn handle(
        self,
        input: coglet_engine::StepInput,
        host: &mut dyn coglet_engine::Host,
    ) -> coglet_engine::StepOutcome {
        let outcome = coglet_engine::Instance::handle(self.0, input, host);
        assert!(
            outcome.result.is_ok(),
            "actual WAMR guest must finish before the cut"
        );
        std::fs::write(self.1, b"{\"latched\":true}").unwrap();
        outcome
    }
}
