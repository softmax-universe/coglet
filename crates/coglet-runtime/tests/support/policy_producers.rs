//! Real ADR-0033 producer endpoint/daemon tests. No in-process producer substitutes.
#[path = "policy_attestation.rs"]
mod attestation;
use super::*;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

include!("policy_reply_schema.rs");
include!("policy_producer_helpers.rs");
include!("policy_producer_cases.rs");
include!("policy_emergency_cases.rs");

/// Clock mapping is established by authorized start, not by the first adapter
/// handshake or by observing health. Deliberately no guest event is delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_native_start_retains_health_clock_across_real_restart() {
    let mut d = Daemon::with(
        0xfa, // Unique from shadow-turn fixtures (which use 0xb1..=0xb6).
        Opts {
            no_adapter: true,
            ..Opts::default()
        },
    )
    .await;
    let a = d.install(WASM_WAT).await;
    let before = d.health(&a).await;
    assert_eq!(
        before["ok"], false,
        "observation cannot create an epoch: {before}"
    );
    assert_eq!(before["error"]["code"], "unavailable");
    applied(&d.env.simple("hub.start").await);
    let first = d.health(&a).await;
    assert_eq!(first["ok"], true, "idle start health: {first}");
    assert_eq!(first["result"]["lifecycle"], "running");
    assert_eq!(
        first["result"]["counters"],
        json!({"attempted":0,"committed":0,"failed":0,"budget_exceeded":0})
    );
    assert_eq!(first["result"]["attempt_fence"], "clear");
    assert_eq!(first["result"]["output_lease_state"], "closed");
    let next = d.health(&a).await;
    assert_eq!(next["ok"], true, "{next}");
    assert!(
        next["result"]["observation_sequence"].as_u64().unwrap()
            > first["result"]["observation_sequence"].as_u64().unwrap()
    );
    let anchor = first["result"]["clock"]["runtime_anchor"].clone();
    assert_eq!(next["result"]["clock"]["runtime_anchor"], anchor);
    d.restart_without_attempts(|_| {}).await;
    let reopened = d.health(&a).await;
    assert_eq!(reopened["ok"], true, "reopened idle health: {reopened}");
    assert_eq!(reopened["result"]["lifecycle"], "running");
    assert_eq!(reopened["result"]["clock"]["runtime_anchor"], anchor);
    assert_eq!(
        reopened["result"]["clock"]["supervisor_boot"],
        first["result"]["clock"]["supervisor_boot"]
    );
    assert!(
        reopened["result"]["clock"]["logical_millis"]
            .as_u64()
            .unwrap()
            >= next["result"]["clock"]["logical_millis"].as_u64().unwrap()
    );
    assert!(
        reopened["result"]["observation_sequence"].as_u64().unwrap()
            > next["result"]["observation_sequence"].as_u64().unwrap()
    );
    assert_ne!(
        reopened["result"]["producer_instance"],
        first["result"]["producer_instance"]
    );
    assert_eq!(reopened["result"]["counters"], first["result"]["counters"]);
    assert_eq!(reopened["result"]["output_lease_state"], "closed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_running_recovery_never_infers_missing_health_clock() {
    let mut d = Daemon::with(
        0xfb, // Independent endpoint identities, including under parallel tests.
        Opts {
            // Keep the listener configured: failed recovery must not let its
            // attachment create a replacement epoch after faulting the coglet.
            no_adapter: false,
            receiver: true,
            ..Opts::default()
        },
    )
    .await;
    let a = d.install(WASM_WAT).await;
    let start = d.env.simple("hub.start").await;
    applied(&start);
    assert_eq!(d.health(&a).await["ok"], true);
    d.restart_without_attempts(|store| {
        // Construct a legacy/incomplete epoch only after SIGKILL+reap. This
        // exercises the actual daemon recovery admission, not a fake clock.
        let mut state = store.state().unwrap().clone();
        assert!(state["clock_anchor"].is_object());
        state["clock_anchor"] = Value::Null;
        store.commit(&state, None).unwrap();
    })
    .await;
    let status = d.env.simple("hub.status").await;
    assert_eq!(status["result"]["state"], "faulted", "{status}");
    let health = d.health(&a).await;
    assert_eq!(health["ok"], false, "{health}");
    assert_eq!(health["error"]["code"], "unavailable");
    let mut params = d.pins(&a);
    let attested = d.local("attest_applied", params.clone()).await;
    assert_eq!(
        attested["ok"], true,
        "applied bytes are not running health: {attested}"
    );
    params["daemon_instance"] = attested["daemon_instance"].clone();
    assert_eq!(d.local("enable_output_lease", params).await["ok"], false);
    // The durable recovery fault must survive another process lifetime too.
    d.restart_without_attempts(|store| {
        assert_eq!(store.state().unwrap()["clock_anchor"], Value::Null);
    })
    .await;
    let health = d.health(&a).await;
    assert_eq!(
        health["ok"], false,
        "second restart remapped clock: {health}"
    );
    assert_eq!(health["error"]["code"], "unavailable");
    // Identical install returns its retained receipt, not fresh recovery
    // authority. It must not attach a listener and manufacture a clock either.
    let installed = d.env.install(&a.initial, &d.delegation).await;
    applied(&installed);
    let retry_listener = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if let Ok(stream) = UnixStream::connect(&d.socket).await {
                break stream;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        retry_listener.is_err(),
        "install retry attached faulted adapter"
    );
    let health = d.health(&a).await;
    assert_eq!(
        health["ok"], false,
        "install retry remapped clock: {health}"
    );
    assert_eq!(health["error"]["code"], "unavailable");
    // A validly authorized action rejection is not epoch-recovery authority.
    let action = json!({"id":"a7".repeat(16),"coglet":d.env.coglet,
        "capability":"test.move","args":{},"deadline":0,"correlation_id":"a8".repeat(16)});
    let request = d.env.request("hub.actions", json!({"action":action}));
    let rejected = d.env.call(request.clone()).await;
    assert_eq!(rejected["error"]["code"], "unavailable", "{rejected}");
    let health = d.health(&a).await;
    assert_eq!(health["ok"], false, "action inferred clock: {health}");
    // Only a fresh authorized operation may recover the idle epoch. The
    // configured adapter must become reachable in this same process lifetime.
    applied(&d.env.simple("hub.start").await);
    let rejected = d.env.call(request).await;
    assert_eq!(rejected["result"]["accepted"], false, "{rejected}");
    assert_eq!(rejected["result"]["error"]["code"], "deadline_exceeded");
    let health = d.health(&a).await;
    assert_eq!(health["ok"], true, "fresh start health: {health}");
    assert_eq!(health["result"]["lifecycle"], "running");
    let adapter = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match UnixStream::connect(&d.socket).await {
                Ok(stream) => break stream,
                Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    })
    .await
    .expect("fresh authorized start attaches configured adapter");
    drop(adapter);
    d.child.kill_and_wait();
    let store = coglet_runtime::DurableStore::open(&d.wal()).unwrap();
    assert!(store.records().is_empty());
    assert!(store.state().unwrap()["clock_anchor"].is_object());
}

struct Daemon {
    env: Env,
    child: ChildGuard,
    root: PathBuf,
    config: Value,
    device: iroh::EndpointId,
    delegation: Value,
    socket: PathBuf,
    surface: String,
    nonce: u64,
    // Separate short, private socket directory: Linux sockaddr_un is bounded.
    private: tempfile::TempDir,
    /// Environment of every cogletd spawn (initial and restarts), e.g. the
    /// subprocess-local LD_PRELOAD fault shim. Empty for production-like runs.
    child_env: Vec<(String, String)>,
    action: bool,

    /// Methods whose successful daemon reply was validated against the shared schema.
    seen: std::sync::Mutex<Vec<String>>,
}

#[derive(Clone, Copy, Default)]
struct Opts {
    /// Installed guest emits one real `speech.speak_chunk` action per step.
    action: bool,

    /// LD_PRELOAD WAL-write/BOOTTIME fault shim (inert until armed).
    shim: bool,
    /// Valid receiver authority (hub.inbox/manage.pause grants, delegation and manage pin).
    receiver: bool,
    /// Exercise native start with no adapter listener to initialize the epoch.
    no_adapter: bool,
}
impl Daemon {
    /// Only zero-attempt cases may use this helper; the general restart proof
    /// continues to require actual guest records. Seed only under dead-process
    /// exclusive WAL custody, never through a production control.
    async fn restart_without_attempts(
        &mut self,
        seed: impl FnOnce(&mut coglet_runtime::DurableStore),
    ) {
        self.child.kill_and_wait();
        {
            let mut store = coglet_runtime::DurableStore::open(&self.wal()).unwrap();
            assert!(
                store.records().is_empty(),
                "idle test unexpectedly ran a guest"
            );
            seed(&mut store);
        }
        if self.socket.exists() {
            std::fs::remove_file(&self.socket).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(50), async {
            while self.env.hub.session(self.device).await.is_some() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("idle killed transport retires");
        self.config["invite"] = Value::Null;
        let path = self.root.join("router.json");
        std::fs::write(&path, serde_json::to_vec(&self.config).unwrap()).unwrap();
        let log = self.root.join("idle-restart.log");
        self.child = spawn_child(&path, &log, &self.child_env);
        self.env.session = child_session(&self.env.hub, self.device, &mut self.child, &log).await;
    }
    async fn new(seed: u8) -> Self {
        Self::with(seed, Opts::default()).await
    }
    async fn with(seed: u8, opts: Opts) -> Self {
        let mut options = Options::receipts();

        if opts.receiver {
            options.manage = true;
            options
                .delegation_methods
                .extend(["hub.inbox", "manage.pause", "hub.actions"]);
        }
        let mut env = Env::new(seed, options.clone()).await.unwrap();
        let device_key = key(seed, 4);
        let device = device_key.public();
        let root = env.root.join("policy-child");
        std::fs::create_dir(&root).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now.max(T0) + 100_000;
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            device.to_string(),
            DELEGATION_GEN,
            expires,
            &options.delegation_methods,
        );
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .into_iter()
                .chain(opts.receiver.then_some("hub.inbox"))
                .chain(opts.receiver.then_some("manage.pause"))
                .chain(opts.receiver.then_some("hub.actions"))
                .map(|method| Grant {
                    method: method.into(),
                    // Receiver authority is valid, so only the ID can collide.
                    target: Some(env.coglet.clone()),
                    expires,
                    generation: GRANT_GEN,
                })
                .collect();
            let invite = authority
                .issue_invite(env.hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(env.hub.id(), Some(&invite)).unwrap();
            for ticket in [TICKET, OTHER_TICKET] {
                for grant in &grants {
                    authority
                        .provision_scope(
                            env.hub.id(),
                            &Scope {
                                actor: env.actor.clone(),
                                ticket: Some(ticket.into()),
                            },
                            grant,
                        )
                        .unwrap();
                }
            }
            authority
                .accept_delegation(env.hub.id(), device, &env.coglet, &delegation, || Some(now))
                .unwrap();
        }
        let identity = root.join("identity");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&identity)
            .unwrap()
            .write_all(&device_key.to_bytes())
            .unwrap();
        let invite = env
            .hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let validator = validator_path();
        let mut child_env = vec![];
        if opts.shim {
            let library = root.join("policy_faults.so");
            let source =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/policy_faults.c");
            assert!(
                Command::new("cc")
                    .args(["-shared", "-fPIC", "-Wall", "-Wextra", "-Werror"])
                    .arg(&source)
                    .arg("-o")
                    .arg(&library)
                    .status()
                    .unwrap()
                    .success()
            );
            let canonical = std::fs::canonicalize(&root).unwrap();
            let wal = canonical
                .join("wal")
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            for (k, v) in [
                ("LD_PRELOAD", library.display().to_string()),
                ("COGLET_FAULT_WAL", wal.display().to_string()),
                (
                    "COGLET_FAULT_ARM",
                    root.join("fault-arm").display().to_string(),
                ),
                (
                    "COGLET_FAULT_HITS",
                    root.join("fault-hits").display().to_string(),
                ),
                ("COGLET_FAULT_LEFT", "4".into()),
                (
                    "COGLET_FAULT_STALL",
                    root.join("fault-stall").display().to_string(),
                ),
                (
                    "COGLET_FAULT_STALLED",
                    root.join("fault-stalled").display().to_string(),
                ),
                (
                    "COGLET_FAULT_CLOCK",
                    root.join("fault-clock").display().to_string(),
                ),
            ] {
                child_env.push((k.into(), v));
            }
        }
        let private = tempfile::Builder::new().prefix("pp-").tempdir().unwrap();
        std::fs::set_permissions(private.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = private.path().join("a");
        let producer = private.path().join("p");
        let surface = format!("surface:{}", key(seed, 5).public());
        let binding = root.join("binding.json");
        std::fs::write(
            &binding,
            serde_json::to_vec(&json!({"surface":surface,"permitted_coglets":[env.coglet]}))
                .unwrap(),
        )
        .unwrap();
        let config = json!({"hub":env.hub.id().to_string(),"device":device.to_string(),
            "identity_path":identity,"authority_path":authority_path,"validator_path":validator,
            "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),
            "catalog":if opts.action { act_catalog() } else { restart_adapter::catalog() },
            "grants":{"coglet":env.coglet,"operations":operations(opts.action),"resources":["audio.mic","audio.speaker"]},
            "targets":{(env.coglet.clone()):{"grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
                "manage": if opts.receiver { json!({"read_paths":["/data/","@step/"],"write_paths":["/data/notes/"]}) } else { json!({}) },
                "native_schedule":{"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}}},
            "kill_switch":env.root.join("kill.json"),"hub_addr":env.hub.addr().ip_addrs().next().unwrap(),"invite":invite,
            "adapter":if opts.no_adapter { Value::Null } else { json!({"socket":socket,"binding":binding,"uid":unsafe {libc::geteuid()},"coglet":env.coglet}) },
            "profile":{"socket":producer,"principals":[{"principal":"policy","uid":unsafe {libc::geteuid()},
                "actor":env.actor,"target":env.coglet,"ticket":OTHER_TICKET,
                "stop":{"actor":env.actor,"ticket":TICKET,"operation_id":correlation(0xeeee),"params":{}}}]}});
        let path = root.join("router.json");
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = root.join("child.log");
        let mut child = spawn_child(&path, &log, &child_env);
        env.session = child_session(&env.hub, device, &mut child, &log).await;
        assert_eq!(env.simple("hub.status").await["result"]["state"], "stopped");
        Self {
            env,
            child,
            root,
            config,
            device,
            delegation,
            socket,
            surface,
            nonce: 0,
            private,
            child_env,
            action: opts.action,

            seen: Default::default(),
        }
    }
    fn pins(&self, bundle: &PatchFixture) -> Value {
        let patch = coglet_proto::wire::decode(&bundle.bytes).unwrap();
        let generation = patch["generation"].as_u64().unwrap();
        let wasm = hex::decode(
            patch["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|file| file["path"] == "bin/step.wasm")
                .unwrap()["bytes"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        json!({"generation":generation,"commit":bundle.tip,"executable_sha256":coglet_runtime::digest(&wasm)})
    }
    fn frame(&mut self, method: &str, params: Value) -> Value {
        self.nonce += 1;
        json!({"version":1,"method":method,"nonce":format!("n{}",self.nonce),"principal":"policy",
            "actor":self.env.actor,"target":self.env.coglet,"ticket":OTHER_TICKET,"params":params})
    }
    async fn raw(&self, frame: Value) -> Value {
        let mut stream = UnixStream::connect(self.private.path().join("p"))
            .await
            .unwrap();
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        stream.write_all(&bytes).await.unwrap();
        let mut line = String::new();
        tokio::time::timeout(
            Duration::from_secs(8),
            BufReader::new(stream).read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        let reply: Value =
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("producer reply {line:?}: {e}"));
        self.conform(&frame, &reply);
        reply
    }
    /// EVERY actual daemon reply (success and failure) must satisfy the shared
    /// closed schema; successes must also satisfy the envelope-echo, pin and
    /// counter-reconciliation rules the schema cannot express.
    fn conform(&self, frame: &Value, reply: &Value) {
        let schema: Value = serde_json::from_str(reply_schema::SCHEMA).unwrap();
        assert!(
            reply_schema::valid(&schema, &schema, reply),
            "daemon reply violates the shared schema: {reply}"
        );
        if reply["ok"] != true {
            assert!(
                reply["nonce"].is_null() || reply["nonce"] == frame["nonce"],
                "{reply}"
            );
            return;
        }
        let method = reply["method"].as_str().unwrap().to_owned();
        for field in ["method", "nonce", "principal", "actor", "target", "ticket"] {
            assert_eq!(reply[field], frame[field], "envelope {field}: {reply}");
        }
        let (result, params) = (&reply["result"], &frame["params"]);
        if matches!(
            method.as_str(),
            "attest_applied" | "observe_health" | "enable_output_lease"
        ) {
            for pin in ["generation", "commit", "executable_sha256"] {
                assert_eq!(result[pin], params[pin], "{method} pin {pin}: {reply}");
            }
        }
        if method == "attest_applied" {
            attestation::validate(result)
                .unwrap_or_else(|e| panic!("attest semantics {e}: {reply}"));
        }
        if method == "enable_output_lease" {
            assert_eq!(result["daemon_instance"], params["daemon_instance"]);
        }
        if matches!(
            method.as_str(),
            "enable_output_lease" | "revoke_output_lease"
        ) {
            assert_eq!(result["daemon_instance"], reply["daemon_instance"]);
        }
        if method == "observe_health" {
            let n = |k: &str| result["counters"][k].as_u64().unwrap();
            let unresolved = u64::from(result["attempt_fence"] == "uncertain");
            assert_eq!(n("committed") + n("failed") + unresolved, n("attempted"));
            assert!(n("budget_exceeded") <= n("failed"), "{reply}");
        }
        self.seen.lock().unwrap().push(method);
    }
    async fn local(&mut self, method: &str, params: Value) -> Value {
        let frame = self.frame(method, params);
        self.raw(frame).await
    }
    fn manifest(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"version":"1.0","id":self.env.coglet,
            "subscriptions":["speech.start"],"required_capabilities":operations(self.action),
            "exclusive_outputs":["audio.mic","audio.speaker"],"budgets":{"compute":10000,
            "compute_mode":native_compute_mode(),"memory_pages":2,"wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}})).unwrap()
    }
    async fn install(&mut self, wat: &str) -> PatchFixture {
        let manifest = self.manifest();
        let bundle = self
            .env
            .bundle_wasm(1, None, &[("manifest.json", &manifest)], wat);
        let pushed = self.env.push(&bundle).await;
        assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
        let installed = self.env.install(&bundle.initial, &self.delegation).await;
        applied(&installed);
        let attested = self.local("attest_applied", self.pins(&bundle)).await;
        assert_eq!(attested["ok"], true, "{attested}");
        assert_eq!(
            attested["result"]["initial"]["code"]["operation_id"],
            operation_id(&pushed)
        );
        assert_eq!(
            attested["result"]["initial"]["install"]["operation_id"],
            operation_id(&installed)
        );
        assert_eq!(
            attested["result"]["initial"]["code"]["scope"]["ticket"],
            TICKET
        );
        bundle
    }
    /// With the foundation on, `speech.*` ingress needs an explicit Owner
    /// binding for this source and kind, and reading that target then needs a
    /// bound actor. `cogletd` has no control that creates either, so write the
    /// initial pin (epoch one, this fixture's actor only) into the installed
    /// target's WAL while the daemon is dead, before any guest step. A bound
    /// target with no committed step refuses `hub.status`, so this is not
    /// part of `install`.
    async fn provision_speech_owner(&mut self) {
        if !cfg!(feature = "private-ownership-foundation") {
            return;
        }
        let surface = self.surface.clone();
        let actor = self.env.actor.clone();
        self.restart_without_attempts(|store| {
            let mut state = store.state().unwrap().clone();
            state["private_bindings"][surface] = json!({"epoch":1,
                "role":{"role":"owner","kinds":["speech.start"],"actors":[actor]}});
            store.commit(&state, None).unwrap();
        })
        .await;
    }
    async fn enable(&mut self, bundle: &PatchFixture) -> Value {
        let attested = self.local("attest_applied", self.pins(bundle)).await;
        assert_eq!(attested["ok"], true, "{attested}");
        let mut params = self.pins(bundle);
        params["daemon_instance"] = attested["daemon_instance"].clone();
        let enabled = self.local("enable_output_lease", params).await;
        assert_eq!(enabled["ok"], true, "{enabled}");
        enabled
    }
    async fn execute(&mut self, bundle: &PatchFixture) -> UnixStream {
        self.provision_speech_owner().await;
        self.provision_speech_owner().await;
        applied(&self.env.simple("hub.start").await);
        self.enable(bundle).await;
        let link =
            restart_adapter::events(&self.socket, &self.surface, &self.env.coglet, 1, 1).await;
        // Both events, so that a private-bound target is quiescent and its
        // `hub.status` is exportable when this returns.
        let both = cfg!(feature = "private-ownership-foundation");
        self.step_at_least(bundle, if both { 2 } else { 1 }).await;
        link
    }
    async fn failed_health(&mut self, bundle: &PatchFixture) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let sample = self.local("observe_health", self.pins(bundle)).await;
                assert_eq!(sample["ok"], true, "{sample}");
                if sample["result"]["counters"]["failed"].as_u64().unwrap() > 0 {
                    return sample;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("real failed native attempt reaches producer counters")
    }
    fn wal(&self) -> PathBuf {
        self.root
            .join("wal")
            .join(coglet_runtime::digest(self.env.coglet.as_bytes()))
            .join("state.wal")
    }
    async fn restart(&mut self) -> Vec<Value> {
        self.restart_with(|_| {}).await
    }
    /// SIGKILL, take exclusive WAL custody, then respawn with edited config.
    async fn restart_with(&mut self, edit: impl FnOnce(&mut Value)) -> Vec<Value> {
        self.restart_full(edit, |_| {}).await
    }
    /// As `restart_with`, but `seed` may append ONE legitimate state frame through
    /// the real DurableStore while the killed child's exclusive WAL custody is held.
    async fn restart_full(
        &mut self,
        edit: impl FnOnce(&mut Value),
        seed: impl FnOnce(&mut coglet_runtime::DurableStore),
    ) -> Vec<Value> {
        self.child.kill_and_wait();
        // Exclusive WAL custody is obtained only after the exact child was reaped.
        let records = {
            let mut store = coglet_runtime::DurableStore::open(&self.wal()).unwrap();
            seed(&mut store);
            store.records().to_vec()
        };
        assert!(
            !records.is_empty(),
            "every named test must execute a real native guest"
        );
        for record in &records {
            assert_eq!(
                record["engine"]["policy"],
                native_compute_mode(),
                "{record}"
            );
            assert!(record["usage"]["compute"].as_u64().unwrap() > 0, "{record}");
        }
        if self.socket.exists() {
            std::fs::remove_file(&self.socket).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(50), async {
            while self.env.hub.session(self.device).await.is_some() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("old SIGKILL transport retires");
        self.config["invite"] = Value::Null;
        edit(&mut self.config);
        let path = self.root.join("router.json");
        std::fs::write(&path, serde_json::to_vec(&self.config).unwrap()).unwrap();
        let log = self.root.join("restart.log");
        self.child = spawn_child(&path, &log, &self.child_env);
        self.env.session = child_session(&self.env.hub, self.device, &mut self.child, &log).await;
        records
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attestation_matches_applied_generation_after_restart() {
    let mut d = Daemon::new(0x91).await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await;
    let initial = d.local("attest_applied", d.pins(&a)).await;
    let b = d.env.bundle(2, Some(&a.tip), &[("revision", b"B")]);
    let pushed_b = d.env.push(&b).await;
    applied(&pushed_b);
    let attested_b = d.local("attest_applied", d.pins(&b)).await;
    assert_eq!(attested_b["ok"], true, "{attested_b}");
    assert_eq!(attested_b["result"]["generation"], 2);
    assert_eq!(
        attested_b["result"]["code"]["operation_id"],
        operation_id(&pushed_b)
    );
    assert_eq!(
        attested_b["result"]["initial"],
        initial["result"]["initial"]
    );
    // Restore the EXACT A tree via a newly signed, higher-generation patch.
    // Revision equality alone cannot describe this activation.
    let mut patch = coglet_proto::wire::decode(&a.bytes).unwrap();
    patch["base"] = json!(b.tip);
    patch["generation"] = json!(3);
    patch["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":"revision"}));
    patch["files"]
        .as_array_mut()
        .unwrap()
        .sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
        .unwrap()
        .preimage(&d.env.hub.id().to_string(), &d.env.coglet)
        .unwrap();
    patch["signature"] = json!(hex::encode(d.env.hub_key.sign(&preimage).to_bytes()));
    let returned = PatchFixture {
        bytes: coglet_proto::wire::encode(&patch).unwrap(),
        tip: a.tip.clone(),
        initial: a.initial.clone(),
    };
    let pushed_a = d.env.push(&returned).await;
    applied(&pushed_a);
    let mut returned_pins = d.pins(&a);
    returned_pins["generation"] = json!(3);
    let before = d.local("attest_applied", returned_pins.clone()).await;
    assert_eq!(before["ok"], true, "{before}");
    assert_eq!(before["result"]["commit"], a.tip);
    assert_eq!(before["result"]["generation"], 3);
    assert_eq!(
        before["result"]["code"]["operation_id"],
        operation_id(&pushed_a)
    );
    assert_eq!(before["result"]["initial"], initial["result"]["initial"]);
    assert_eq!(
        d.local("attest_applied", d.pins(&a)).await["ok"],
        false,
        "A commit must not make generation 1 current again"
    );
    let mut forged = d.frame("attest_applied", d.pins(&a));
    forged["actor"] = json!(d.env.other_actor);
    assert_eq!(d.raw(forged).await["error"]["code"], "permission_denied");
    // Unknown method / principal / extra member through the real daemon.
    let mut unknown = d.frame("attest_applied", d.pins(&a));
    unknown["method"] = json!("promote_generation");
    assert_eq!(d.raw(unknown).await["ok"], false);
    let mut stranger = d.frame("attest_applied", d.pins(&a));
    stranger["principal"] = json!("stranger");
    assert_eq!(d.raw(stranger).await["error"]["code"], "permission_denied");
    let mut extra = d.pins(&a);
    extra["generation_hint"] = json!(2);
    assert_eq!(d.local("attest_applied", extra).await["ok"], false);
    let mut changed = d.pins(&a);
    changed["executable_sha256"] = json!("00".repeat(32));
    assert_eq!(d.local("attest_applied", changed).await["ok"], false);
    drop(link);
    d.restart().await;
    let after = d.local("attest_applied", returned_pins).await;
    assert_eq!(after["ok"], true, "{after}");
    assert_eq!(after["result"], before["result"]);
    assert_ne!(after["daemon_instance"], before["daemon_instance"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn health_counters_bound_to_generation_and_reject_stale() {
    let mut d = Daemon::new(0x92).await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await;
    let first = d.local("observe_health", d.pins(&a)).await;
    assert_eq!(first["ok"], true, "{first}");
    assert!(first["result"]["counters"]["committed"].as_u64().unwrap() > 0);
    let second = d.local("observe_health", d.pins(&a)).await;
    assert!(
        second["result"]["observation_sequence"].as_u64().unwrap()
            > first["result"]["observation_sequence"].as_u64().unwrap(),
        "{second}"
    );
    let mut stale = d.pins(&a);
    stale["generation"] = json!(2);
    assert_eq!(d.local("observe_health", stale).await["ok"], false);
    let mut stale = d.pins(&a);
    stale["commit"] = json!("00".repeat(20));
    assert_eq!(d.local("observe_health", stale).await["ok"], false);
    let mut forged = d.frame("observe_health", d.pins(&a));
    forged["params"]["counters"] = json!({"committed":999});
    assert_eq!(d.raw(forged).await["ok"], false);
    // The adapter admits two events. A running observation is not a freeze:
    // another attempt may begin or finish before SIGKILL. Stop at the actual
    // daemon safe boundary before taking the exact persistence reference.
    applied(&d.env.simple("hub.stop").await);
    let stable = d.local("observe_health", d.pins(&a)).await;
    assert_eq!(stable["ok"], true, "{stable}");
    assert_eq!(stable["result"]["attempt_fence"], "clear", "{stable}");
    for counter in ["attempted", "committed", "failed", "budget_exceeded"] {
        assert!(
            stable["result"]["counters"][counter].as_u64().unwrap()
                >= second["result"]["counters"][counter].as_u64().unwrap(),
            "counter {counter} regressed: {second} -> {stable}"
        );
    }
    drop(link);
    d.restart().await;
    let after = d.local("observe_health", d.pins(&a)).await;
    assert_eq!(after["ok"], true, "{after}");
    assert_eq!(after["result"]["counters"], stable["result"]["counters"]);
    assert_eq!(after["result"]["output_lease_state"], "closed");
    superseded_generation_health().await;
    // Independent real signed activations exercise trap and budget outcomes.
    // Each is crash/reopened too; no synthetic counter injection.
    for (seed, body, budget) in [
        (0x95, "unreachable))", false),
        (0x96, "(loop br 0) i32.const 0))", true),
    ] {
        let mut failure = Daemon::new(seed).await;
        let wat = WASM_WAT.replace("i32.const 0))", body);
        let bundle = failure.install(&wat).await;
        failure.provision_speech_owner().await;
        applied(&failure.env.simple("hub.start").await);
        failure.enable(&bundle).await;
        let adapter =
            restart_adapter::events(&failure.socket, &failure.surface, &failure.env.coglet, 1, 1)
                .await;
        let observed = failure.failed_health(&bundle).await;
        assert_eq!(observed["result"]["counters"]["committed"], 0);
        assert_eq!(
            observed["result"]["counters"]["budget_exceeded"]
                .as_u64()
                .unwrap()
                > 0,
            budget,
            "{observed}"
        );
        applied(&failure.env.simple("hub.stop").await);
        let stable = failure.local("observe_health", failure.pins(&bundle)).await;
        assert_eq!(stable["ok"], true, "{stable}");
        assert_eq!(stable["result"]["attempt_fence"], "clear", "{stable}");
        for counter in ["attempted", "committed", "failed", "budget_exceeded"] {
            assert!(
                stable["result"]["counters"][counter].as_u64().unwrap()
                    >= observed["result"]["counters"][counter].as_u64().unwrap(),
                "counter {counter} regressed: {observed} -> {stable}"
            );
        }
        drop(adapter);
        failure.restart().await;
        let recovered = failure.local("observe_health", failure.pins(&bundle)).await;
        assert_eq!(recovered["ok"], true, "{recovered}");
        assert_eq!(
            recovered["result"]["counters"],
            stable["result"]["counters"]
        );
    }
}

/// ADR-0043 P2 oracle: a successor signed generation with DIFFERENT executable
/// bytes is actually applied by the real daemon. The superseded pin is refused,
/// the new activation counts only its own attempts, and the exact quiescent
/// counters survive a SIGKILL + WAL reopen. Counts are taken without a stop:
/// quiescence is "every event fed so far was attempted and resolved", which is
/// exact because the test is the only event source.
async fn superseded_generation_health() {
    /// Poll the real producer until exactly `want` attempts are resolved.
    async fn settled(d: &mut Daemon, pins: &Value, want: u64) -> Value {
        let mut last = Value::Null;
        let done = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let sample = d.local("observe_health", pins.clone()).await;
                assert_eq!(sample["ok"], true, "{sample}");
                let counters = &sample["result"]["counters"];
                assert!(counters["attempted"].as_u64().unwrap() <= want, "{sample}");
                last = sample;
                if last["result"]["counters"]["committed"] == want
                    && last["result"]["attempt_fence"] == "clear"
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(
            done.is_ok(),
            "fed events never settled: {last}\ndaemon log: {}",
            std::fs::read_to_string(d.root.join("restart.log")).unwrap_or_default()
        );
        last
    }
    let exact = |n: u64| json!({"attempted":n,"committed":n,"failed":0,"budget_exceeded":0});
    let mut d = Daemon::new(0x99).await;
    let a = &d.install(WASM_WAT).await;
    // Two real events are fed to generation 1.
    let link = d.execute(a).await;
    let a_pins = d.pins(a);
    let a_final = &settled(&mut d, &a_pins, 2).await;
    assert_eq!(a_final["result"]["counters"], exact(2), "{a_final}");
    // Different executable bytes, same behavior: only `abi_alloc` changes.
    let wat = WASM_WAT.replacen("i32.const 0) ", "i32.const 16) ", 1);
    assert_ne!(wat, WASM_WAT);
    let manifest = d.manifest();
    let b = d.env.bundle_wasm(
        2,
        Some(&a.tip),
        &[("manifest.json", &manifest), ("revision", b"B")],
        &wat,
    );
    let (push_id, pushing) = begin_push(&mut d.env, &b);
    assert_eq!(pushing.await.unwrap()["result"]["state"], "applied");
    let b_pins = d.pins(&b);
    assert_eq!(b_pins["generation"], 2);
    assert_ne!(b_pins["commit"], a_pins["commit"]);
    assert_ne!(
        b_pins["executable_sha256"], a_pins["executable_sha256"],
        "successor must carry different executable bytes"
    );
    let attested = d.local("attest_applied", b_pins.clone()).await;
    assert_eq!(attested["ok"], true, "{attested}");
    assert_eq!(attested["result"]["code"]["operation_id"], push_id);
    // The superseded generation is refused for health AND attestation, with
    // its formerly valid pins, and so are cross-generation pin mixtures.
    let superseded = d.local("observe_health", a_pins.clone()).await;
    assert_eq!(producer_code(&superseded), "conflict", "{superseded}");
    let superseded = d.local("attest_applied", a_pins.clone()).await;
    assert_eq!(producer_code(&superseded), "conflict", "{superseded}");
    for pin in ["generation", "commit", "executable_sha256"] {
        let mut mixed = b_pins.clone();
        mixed[pin] = a_pins[pin].clone();
        let reply = d.local("observe_health", mixed).await;
        assert_eq!(reply["ok"], false, "stale {pin} accepted: {reply}");
    }
    // Counter separation at the cut: no event is outstanding, so the new
    // activation has attempted NOTHING although generation 1 committed work.
    let fresh = d.local("observe_health", b_pins.clone()).await;
    assert_eq!(fresh["ok"], true, "{fresh}");
    assert_eq!(
        fresh["result"]["counters"],
        exact(0),
        "successor inherited the superseded generation's counters: {fresh}"
    );
    assert_eq!(fresh["result"]["activation"]["kind"], "code", "{fresh}");
    assert_eq!(fresh["result"]["applied_operation_id"], push_id);
    assert_ne!(
        fresh["result"]["activation"], a_final["result"]["activation"],
        "{fresh}"
    );
    // The lease was bound to generation 1's exact pins: the cut revoked it, and
    // a revoked gate never re-enables in this process.
    assert_eq!(fresh["result"]["output_lease_state"], "revoked", "{fresh}");
    drop(link);
    // Generation 1's retained stop is resolved under its original context; a
    // new lease then needs a fresh stop ID (policy-local-interface: Custody).
    let reconciled = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(reconciled["result"]["state"], "stopped", "{reconciled}");
    // WAL reopen #1: the cut itself is durable, still with zero attempts.
    d.restart_with(|config| {
        config["profile"]["principals"][0]["stop"]["operation_id"] = json!(correlation(0xeef0));
    })
    .await;
    let reopened = d.local("observe_health", b_pins.clone()).await;
    assert_eq!(reopened["result"]["counters"], exact(0), "{reopened}");
    assert_eq!(
        reopened["result"]["activation"],
        fresh["result"]["activation"]
    );
    let superseded = d.local("observe_health", a_pins.clone()).await;
    assert_eq!(producer_code(&superseded), "conflict", "{superseded}");
    // Real WAMR execution of the successor bytes moves only ITS counters.
    applied(&d.env.simple("hub.start").await);
    d.enable(&b).await;
    let link = restart_adapter::events(&d.socket, &d.surface, &d.env.coglet, 2, 3).await;
    let stable = settled(&mut d, &b_pins, 2).await;
    assert_eq!(stable["result"]["counters"], exact(2), "{stable}");
    assert_eq!(stable["result"]["lifecycle"], "running", "{stable}");
    assert_eq!(stable["result"]["output_lease_state"], "enabled");
    let n = |sample: &Value, k: &str| sample["result"]["counters"][k].as_u64().unwrap();
    drop(link);
    // Exact quiescent reference across SIGKILL and a real WAL reopen.
    let records = d.restart().await;
    assert_eq!(
        records.len() as u64,
        n(a_final, "committed") + n(&stable, "committed"),
        "WAL step records are the sum of both activations' commits"
    );
    let reopened = d.local("observe_health", b_pins.clone()).await;
    assert_eq!(reopened["ok"], true, "{reopened}");
    assert_eq!(reopened["result"]["counters"], stable["result"]["counters"]);
    assert_eq!(
        reopened["result"]["activation"],
        stable["result"]["activation"]
    );
    assert_eq!(reopened["result"]["output_lease_state"], "closed");
    assert_ne!(
        reopened["result"]["producer_instance"],
        stable["result"]["producer_instance"]
    );
    let superseded = d.local("observe_health", a_pins.clone()).await;
    assert_eq!(producer_code(&superseded), "conflict", "{superseded}");
    let superseded = d.local("attest_applied", a_pins).await;
    assert_eq!(producer_code(&superseded), "conflict", "{superseded}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_health_is_unavailable_after_restart() {
    let mut d = Daemon::with(
        0x97,
        Opts {
            receiver: true,
            ..Opts::default()
        },
    )
    .await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await;
    let before = d.local("observe_health", d.pins(&a)).await;
    assert_eq!(before["ok"], true, "{before}");
    assert!(before["result"]["counters"]["committed"].as_u64().unwrap() > 0);
    applied(&d.env.simple("manage.pause").await);
    assert_eq!(
        d.env.simple("hub.status").await["result"]["state"],
        "paused"
    );
    let paused = d.local("observe_health", d.pins(&a)).await;
    assert_eq!(paused["ok"], false, "{paused}");
    assert_eq!(paused["error"]["code"], "unavailable", "{paused}");
    drop(link);
    // SIGKILL/reopen also verifies that the WAL contains real WAMR work.
    d.restart().await;
    assert_eq!(
        d.env.simple("hub.status").await["result"]["state"],
        "paused"
    );
    let reopened = d.local("observe_health", d.pins(&a)).await;
    assert_eq!(reopened["ok"], false, "{reopened}");
    assert_eq!(reopened["error"]["code"], "unavailable", "{reopened}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emergency_output_revoke_is_synchronous_without_router() {
    let mut d = Daemon::with(
        0x93,
        Opts {
            action: true,
            ..Opts::default()
        },
    )
    .await;
    let a = d.install(&action_wat(&d.env.coglet)).await;
    // Real guest action output is physically received BEFORE the revoke.
    let (mut link, act) = d.execute_action(&a).await;
    assert!(
        put(
            &mut link,
            "accept",
            json!({"id":act["body"]["action"]["id"],
        "correlation_id":act["body"]["action"]["correlation_id"],"accepted":true})
        )
        .await
    );
    // A real SQLite exclusive writer makes receiving-side authority unavailable.
    let db = rusqlite::Connection::open(d.root.join("authority.sqlite")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let start = tokio::time::Instant::now();
    let revoked = d.reserved("revoke_output_lease", json!({})).await;
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "revoke waited for SQL: {revoked}"
    );
    assert_eq!(revoked["ok"], true, "{revoked}");
    assert_eq!(revoked["result"]["gate"], "closed");
    assert_eq!(revoked["result"]["in_flight_drained"], true, "{revoked}");
    db.execute_batch("ROLLBACK;").unwrap();
    // Publication refusal may disconnect the adapter and discard queued events;
    // another guest commit after revoke is not required. The physical output
    // oracle is unchanged kernel receive-queue bytes, including after the
    // session ends quiescent so SIGKILL cannot interrupt a guest attempt.
    let queued = queued_bytes(&link);
    for seq in 3..=6 {
        let _ = feed(&mut link, &d.surface, seq).await;
    }
    d.adapter_session_ended(&mut link, &a, 6).await;
    assert_eq!(queued_bytes(&link), queued, "action exposed after revoke");
    let mut raw = vec![0; queued];
    link.read_exact(&mut raw).await.unwrap();
    whole_frames(&raw);
    // The profile fences ALL adapter frames, including a new hello reply.
    let mut probe = UnixStream::connect(&d.socket).await.unwrap();
    let hello=coglet_runtime::cbor(&json!({"type":"hello","body":{"surface":d.surface,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"d".repeat(32)}})).unwrap();
    probe.write_u32(hello.len() as u32).await.unwrap();
    probe.write_all(&hello).await.unwrap();
    let mut byte = [0];
    let result = tokio::time::timeout(Duration::from_millis(300), probe.read(&mut byte)).await;
    assert!(
        !matches!(result,Ok(Ok(n)) if n>0),
        "frame exposed after revoke"
    );
    drop(link);
    d.restart().await;
    assert_eq!(
        d.local("observe_health", d.pins(&a)).await["result"]["output_lease_state"],
        "closed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emergency_stop_reconciles_original_context_after_restart() {
    let mut d = Daemon::new(0x94).await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await;
    let revoked = d.reserved("revoke_output_lease", json!({})).await;
    assert_eq!(revoked["ok"], true, "{revoked}");
    drop(link);
    let records = d.restart().await;
    let mut wrong = d.frame("reconcile_emergency_stop", json!({}));
    wrong["ticket"] = json!(TICKET);
    assert_eq!(d.raw(wrong).await["error"]["code"], "permission_denied");
    // Held pending-stop authority: a real exclusive SQL writer makes the original
    // stop unknowable. Reconcile fails retryably, applies nothing, and the
    // exact original obligation remains available afterwards.
    let held = d.hold_authority();
    let unavailable = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(unavailable["ok"], false, "{unavailable}");
    assert_eq!(unavailable["error"]["retryable"], true, "{unavailable}");
    held.execute_batch("ROLLBACK;").unwrap();
    drop(held);
    if let Some(unapplied) = d.receipt(&correlation(0xeeee)).await {
        assert!(
            unapplied["type"] == "error" || unapplied["result"]["state"] != "applied",
            "held reconcile applied the stop: {unapplied}"
        );
    }
    // Other principal fields are equally bound; only the retained original runs.
    let mut wrong_actor = d.frame("reconcile_emergency_stop", json!({}));
    wrong_actor["actor"] = json!(d.env.other_actor);
    assert_eq!(
        d.raw(wrong_actor).await["error"]["code"],
        "permission_denied"
    );
    // Immediately after the wrong-actor attempt, BEFORE any authorized
    // recovery: the original stop is still not applied.
    if let Some(unapplied) = d.receipt(&correlation(0xeeee)).await {
        assert!(
            unapplied["type"] == "error" || unapplied["result"]["state"] != "applied",
            "wrong-actor reconcile applied the stop: {unapplied}"
        );
    }
    assert_eq!(
        d.env.simple("hub.status").await["result"]["state"],
        "running",
        "wrong-actor reconcile stopped the coglet"
    );
    let reconciled = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(reconciled["ok"], true, "{reconciled}");
    let repeated = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(
        repeated["result"], reconciled["result"],
        "same original is idempotent"
    );
    assert_eq!(reconciled["result"]["state"], "stopped");
    assert_eq!(reconciled["result"]["operation_id"], correlation(0xeeee));
    if let Some(receipt) = d.receipt(&correlation(0xeeee)).await {
        assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
    }
    let other = d.env.request_with(
        "hub.receipt",
        correlation(0xffff),
        json!({"operation_id":correlation(0xeeee)}),
        &d.env.actor,
        Some(OTHER_TICKET.into()),
    );
    assert_eq!(d.env.call(other).await["type"], "error");
    assert_eq!(
        d.env.simple("hub.status").await["result"]["state"],
        "stopped"
    );
    assert_eq!(
        d.local("observe_health", d.pins(&a)).await["result"]["output_lease_state"],
        "closed"
    );
    d.child.kill_and_wait();
    let store = coglet_runtime::DurableStore::open(&d.wal()).unwrap();
    assert_eq!(
        store.records().len(),
        records.len(),
        "reconciliation must not execute guest steps"
    );
}

/// The authorized lifecycle start path must honor the same armed-ID fence as
/// receiver admission, even though it carries its own start-recovery context.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_cannot_consume_prearmed_emergency_stop_id() {
    let mut d = Daemon::new(0x98).await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await; // authorized start + real guest step + armed E
    let stop_id = correlation(0xeeee);
    // Same authorized actor/ticket as the original stop: only method differs.
    let request = d.env.request_with(
        "hub.start",
        stop_id.clone(),
        json!({}),
        &d.env.actor,
        Some(TICKET.into()),
    );
    let reply = d.env.call(request).await;
    assert_eq!(reply["type"], "error", "{reply}");
    assert_eq!(reply["error"]["code"], "conflict", "{reply}");
    if let Some(unowned) = d.receipt(&stop_id).await {
        assert!(
            unowned["type"] == "error" || unowned["result"]["state"] != "applied",
            "authorized start consumed the stop ID: {unowned}"
        );
    }
    let revoked = d.local("revoke_output_lease", json!({})).await;
    assert_eq!(revoked["ok"], true, "{revoked}");
    let reconciled = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(reconciled["ok"], true, "{reconciled}");
    assert_eq!(reconciled["result"]["state"], "stopped", "{reconciled}");
    assert_eq!(reconciled["result"]["operation_id"], stop_id);
    let receipt = d.receipt(&stop_id).await;
    if let Some(receipt) = &receipt {
        applied(receipt);
        assert_eq!(receipt["result"]["operation_id"], stop_id);
    }
    let attested = d.local("attest_applied", d.pins(&a)).await;
    assert_eq!(attested["ok"], true, "{attested}");
    drop(link);
    d.restart().await;
    assert_eq!(
        d.env.simple("hub.status").await["result"]["state"],
        "stopped"
    );
    let retained = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(retained["ok"], true, "{retained}");
    assert_eq!(retained["result"], reconciled["result"], "{retained}");
    let retained_receipt = d.receipt(&stop_id).await;
    if let Some(retained_receipt) = &retained_receipt {
        applied(retained_receipt);
    }
    assert_eq!(
        retained_receipt.map(|r| r["result"].clone()),
        receipt.map(|r| r["result"].clone())
    );
    let after = d.local("attest_applied", d.pins(&a)).await;
    assert_eq!(after["ok"], true, "{after}");
    assert_eq!(after["result"], attested["result"]);
    assert_ne!(after["daemon_instance"], attested["daemon_instance"]);
}

/// Valid receiver intervention (actor/ticket params, no context, seq 0 and
/// logical_time T0 like the main receiver control). `tag` makes message ids and
/// payloads unique; only the operation `id` differs between controls and collisions.
fn receiver_inbox_at(d: &mut Daemon, id: &str, tag: &str) -> Value {
    let message = json!({"id":tag.repeat(16),"sender":d.env.actor,"event":{"source":d.env.actor,
        "kind":"test.message","seq":0,"logical_time":T0,"payload":{"note":tag},
        "correlation_id":"b2".repeat(16)}});
    let mut params = json!({"message":message});
    params["actor"] = json!(d.env.actor);
    params["ticket"] = json!(d.env.ticket);
    let mut request = d.env.request_with(
        "hub.inbox",
        id.into(),
        params,
        &d.env.actor.clone(),
        Some(d.env.ticket.clone()),
    );
    request.as_object_mut().unwrap().remove("context");
    request
}

/// Admit a valid inbox control and poll the actual receiver to a durable terminal
/// receipt, where one is exportable (see `Daemon::receipt`).
async fn receiver_admit(d: &mut Daemon, id: &str, tag: &str) -> Option<Value> {
    let request = receiver_inbox_at(d, id, tag);
    let admitted = d.env.call(request).await;
    assert_eq!(admitted["type"], "reply", "{admitted}");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let receipt = d.receipt(id).await?;
            assert_eq!(receipt["type"], "reply", "{receipt}");
            if receipt["result"]["state"] != "queued" {
                return Some(receipt);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("receiver reaches a durable terminal receipt")
}

/// Receiver authority is valid (hub.inbox grant, delegation, manage pin): a
/// distinct-ID inbox control is admitted, so the only reason the same request
/// shape at the armed stop ID is rejected is the retained emergency stop ID.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receiver_cannot_consume_prearmed_emergency_stop_id() {
    let mut d = Daemon::with(
        0x95,
        Opts {
            receiver: true,
            ..Opts::default()
        },
    )
    .await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await; // real guest step; arms the emergency obligation (0xeeee)
    let stop_id = correlation(0xeeee);
    let control_id = correlation(0xeef1);
    let before_inbox = d.step(&a).await;
    let control = receiver_admit(&mut d, &control_id, "d1").await;
    if let Some(control) = &control {
        assert_eq!(control["result"]["state"], "applied", "{control}");
    }
    d.step_at_least(&a, before_inbox + 1).await;
    let request = receiver_inbox_at(&mut d, &stop_id, "a1");
    let reply = d.env.call(request).await;
    assert_eq!(reply["type"], "error", "{reply}");
    assert_eq!(reply["error"]["code"], "conflict", "{reply}");
    if let Some(unowned) = d.receipt(&stop_id).await {
        assert!(
            unowned["type"] == "error" || unowned["result"]["state"] != "applied",
            "receiver consumed the stop ID: {unowned}"
        );
    }
    // The exact original stop context survives revoke + restart (real guest records).
    let revoked = d.local("revoke_output_lease", json!({})).await;
    assert_eq!(revoked["ok"], true, "{revoked}");
    drop(link);
    let records = d.restart().await;
    assert!(!records.is_empty());
    let reconciled = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(reconciled["ok"], true, "{reconciled}");
    assert_eq!(reconciled["result"]["state"], "stopped", "{reconciled}");
    assert_eq!(reconciled["result"]["operation_id"], stop_id);
    if let Some(receipt) = d.receipt(&stop_id).await {
        assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
    }
    // The valid control receipt is retained unchanged across restart.
    let retained = d.receipt(&control_id).await;
    assert_eq!(
        retained.map(|r| r["result"].clone()),
        control.map(|r| r["result"].clone())
    );
}

/// Reverse order: the receiver owns the operation ID first (and across a real
/// reopen), then emergency arming with that ID is refused with `conflict`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emergency_arming_refuses_operation_id_already_owned_by_receiver() {
    let mut d = Daemon::with(
        0x96,
        Opts {
            receiver: true,
            ..Opts::default()
        },
    )
    .await;
    let a = d.install(WASM_WAT).await;
    let link = d.execute(&a).await; // real guest step; original obligation 0xeeee armed
    let old_id = correlation(0xeeee);
    let new_id = correlation(0xeeef);
    // Admit while the adapter is live, then require a real guest boundary to
    // consume the inbox stage before stopping. Otherwise the staged boundary
    // correctly fences a new output lease before the ID check can run.
    let before_inbox = d.step(&a).await;
    let owned = receiver_admit(&mut d, &new_id, "c3").await;
    if let Some(owned) = &owned {
        assert_eq!(owned["result"]["state"], "applied", "{owned}");
    }
    d.step_at_least(&a, before_inbox + 1).await;
    let revoked = d.local("revoke_output_lease", json!({})).await;
    assert_eq!(revoked["ok"], true, "{revoked}");
    drop(link);
    let reconciled = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(reconciled["ok"], true, "{reconciled}");
    assert_eq!(reconciled["result"]["operation_id"], old_id);
    // Reopen with the stop configured at the receiver-owned ID.
    let records = d
        .restart_with(|config| {
            config["profile"]["principals"][0]["stop"]["operation_id"] = json!(new_id);
        })
        .await;
    assert!(!records.is_empty());
    let before = d.receipt(&new_id).await.map(|r| r["result"].clone());
    assert_eq!(
        before,
        owned.map(|r| r["result"].clone()),
        "receipt survives reopen"
    );
    applied(&d.env.simple("hub.start").await);
    let attested = d.local("attest_applied", d.pins(&a)).await;
    assert_eq!(attested["ok"], true, "{attested}");
    let mut params = d.pins(&a);
    params["daemon_instance"] = attested["daemon_instance"].clone();
    let enabled = d.local("enable_output_lease", params).await;
    assert_eq!(enabled["ok"], false, "{enabled}");
    assert_eq!(enabled["error"]["code"], "conflict", "{enabled}");
    // Arming must not replace the original, completed obligation; the
    // receiver also keeps its exact receipt.
    let retained = d.local("reconcile_emergency_stop", json!({})).await;
    assert_eq!(retained["ok"], true, "{retained}");
    assert_eq!(retained["result"]["operation_id"], old_id, "{retained}");
    let after = d.receipt(&new_id).await.map(|r| r["result"].clone());
    assert_eq!(after, before);
}
