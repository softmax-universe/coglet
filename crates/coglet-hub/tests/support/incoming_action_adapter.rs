//! Actual DeviceHandler + real UID-authenticated socket adapter, not fabricated
//! hub replies. The finite listener is test-owned and joins before WAL reopen.
use super::*;
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
#[path = "incoming_action_configured.rs"]
mod configured;
#[path = "incoming_action_controls.rs"]
mod controls;
#[path = "incoming_action_pressure.rs"]
mod pressure;

#[path = "incoming_action_relay_tests.rs"]
mod relay_tests;

fn adapter_socket(_root: &std::fs::File, _path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        PathBuf::from(format!("/proc/self/fd/{}/ad/s", _root.as_raw_fd()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        _path.join("ad/s")
    }
}

pub(super) async fn action_env(seed: u8, reference: bool) -> Env {
    let mut options = Options {
        manage: true,
        ..Options::default()
    };
    options
        .delegation_methods
        .extend(["hub.actions", "hub.events", "hub.cancel", "manage.read"]);
    let mut env = Env::new_listener(seed, options, reference).await.unwrap();
    env.retire_handler().await;
    env.config.grants = json!({"coglet":env.coglet,"operations":["expression.set_expression"],"resources":["display.face"]});
    if std::env::var_os("COGLET_INCOMING_CONFIGURED").is_some() {
        let root = std::fs::File::open(&env.root).unwrap();
        let socket = adapter_socket(&root, &env.root);
        let binding = env.root.join("adapter-binding.json");
        std::fs::write(&binding, serde_json::to_vec(&json!({"surface":format!("surface:{}", "bc".repeat(32)),"permitted_coglets":[env.coglet]})).unwrap()).unwrap();
        env.config.adapter = Some(
            serde_json::from_value(json!({
                "socket":socket,"binding":binding,"uid":unsafe { libc::geteuid() },
                "coglet":env.coglet,"grants":null
            }))
            .unwrap(),
        );
        env._adapter_root = Some(root);
    }
    env.reopen_handler(false).await;
    let bundle = env.bundle_guest(1, None, &[], WASM_WAT, 10000);
    assert_eq!(env.push(&bundle).await["type"], "reply");
    let delegation = Env::delegation_for(
        &env.coglet_key,
        &env.coglet,
        env.hub.id().to_string(),
        env.endpoint.id().to_string(),
        DELEGATION_GEN,
        DELEGATION_EXPIRES,
        &env.delegation_methods,
    );
    assert_eq!(
        env.install(&bundle.initial, &delegation).await["type"],
        "reply"
    );
    let start = env.request("hub.start", json!({}));
    assert_eq!(env.call(start).await["result"]["state"], "applied");
    env
}

struct Adapter {
    stream: UnixStream,
    job: Option<std::thread::JoinHandle<()>>,
    _root: std::fs::File,
    surface: String,
}
impl Adapter {
    fn start(env: &Env) -> Self {
        let root = std::fs::File::open(&env.root).unwrap();
        // Linux fd-relative spelling keeps the Unix pathname bounded without
        // placing state outside this test's private scratch directory.
        let path = env
            .config
            .adapter
            .as_ref()
            .map(|a| a.socket.clone())
            .unwrap_or_else(|| adapter_socket(&root, &env.root));
        let surface = format!("surface:{}", "bc".repeat(32));
        let service = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        let job = if env.config.adapter.is_some() {
            None
        } else {
            let listener = coglet_runtime::socket::SurfaceListener::bind(
                &path,
                unsafe { libc::geteuid() },
                coglet_runtime::SurfaceBinding::new(surface.clone(), vec![env.coglet.clone()])
                    .unwrap(),
            )
            .unwrap()
            .with_service(service)
            .unwrap();
            let job = std::thread::spawn(move || {
                if let Err(error) = listener.serve_one() {
                    eprintln!("test adapter listener: {error}");
                }
            });
            Some(job)
        };
        let started = std::time::Instant::now();
        let stream = loop {
            match UnixStream::connect(&path) {
                Ok(stream) => break stream,
                Err(error)
                    if started.elapsed() < Duration::from_secs(5)
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        ) =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("configured adapter connect: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut adapter = Self {
            stream,
            job,
            _root: root,
            surface,
        };
        adapter.send("hello", json!({"surface":adapter.surface,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":correlation(800)}));
        assert_eq!(adapter.read()["type"], "hello_reply");
        adapter.send("capabilities", json!({"revision":1,"clock":0,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":correlation(801)}));
        adapter.send("grants", json!({"epoch":1,"entries":[{"coglet":env.coglet,"operations":["expression.set_expression"],"resources":["display.face"],"expires":60_000_000}],"correlation_id":correlation(802)}));
        adapter
    }
    fn send(&mut self, kind: &str, body: Value) {
        let raw = coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap();
        self.stream
            .write_all(&(raw.len() as u32).to_be_bytes())
            .unwrap();
        self.stream.write_all(&raw).unwrap();
    }
    fn read(&mut self) -> Value {
        let mut header = [0; 4];
        self.stream.read_exact(&mut header).unwrap();
        let mut raw = vec![0; u32::from_be_bytes(header) as usize];
        self.stream.read_exact(&mut raw).unwrap();
        coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap()
    }
    fn act(&mut self) -> Value {
        loop {
            let message = self.read();
            if message["type"] == "act" {
                return message;
            }
            assert_eq!(message["type"], "health", "{message}");
        }
    }
    fn close(self) {
        drop(self.stream);
        if let Some(job) = self.job {
            job.join().unwrap();
        }
    }
}
fn remote_action(env: &mut Env, id: u64) -> Value {
    let now = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .supervised_now()
        .unwrap();
    let action = json!({"id":correlation(id),"coglet":env.coglet,"capability":"expression.set_expression",
        "args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":now+30_000_000,"correlation_id":correlation(id+1)});
    env.request("hub.actions", json!({"action":action}))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_real_adapter_accept_outcome_replay_conflict_restart() {
    action_positive(219, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_reference_listener_accept_outcome_replay_conflict_restart() {
    action_positive(220, true).await;
}

async fn action_positive(seed: u8, reference: bool) {
    let mut env = action_env(seed, reference).await;
    let mut adapter = Adapter::start(&env);
    let request = remote_action(&mut env, 900);
    let original = request.clone();
    let session = env.session.clone();
    let call = tokio::spawn(async move { session.request(request).await.unwrap() });
    let act = tokio::task::block_in_place(|| adapter.act());
    assert!(
        !call.is_finished(),
        "receiver must not invent adapter acceptance"
    );
    let action = &act["body"]["action"];
    let accept =
        json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true});
    adapter.send("accept", accept.clone());
    let reply = call.await.unwrap();
    assert_eq!(reply["result"], accept, "{reply}");
    assert_eq!(env.call(original.clone()).await, reply);
    let mut alias = original.clone();
    alias["correlation_id"] = json!(correlation(999));
    assert_eq!(env.call(alias.clone()).await["result"], accept);
    alias["params"]["action"]["id"] = json!(correlation(998));
    assert_eq!(env.call(alias).await["error"]["code"], "conflict");
    let mut changed = original.clone();
    changed["params"]["action"]["args"]["intensity"] = json!(501);
    assert_eq!(env.call(changed).await["error"]["code"], "conflict");
    let outcome = json!({"id":action["id"],"correlation_id":action["correlation_id"],"status":"succeeded","result":{}});
    adapter.send(
        "event",
        json!({"source":adapter.surface,"kind":"action.outcome","seq":1,"logical_time":1000,
        "payload":outcome,"correlation_id":action["correlation_id"]}),
    );
    let operation = original["correlation_id"].as_str().unwrap().to_owned();
    assert_eq!(
        super::terminal(&mut env, &operation).await["state"],
        "applied"
    );
    tokio::task::block_in_place(|| adapter.close());
    if env.config.adapter.is_some() {
        // Configured listeners are process-lifetime owners. The parent reaps
        // this finite child instead of pretending handler drop stops them.
        return;
    }
    env.restart_handler().await;
    assert_eq!(env.call(original).await, reply);
    let service = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let locked = service.lock().unwrap();
    assert_eq!(locked.incoming_action_outcome(&operation), Some(&outcome));
    assert!(
        locked.records().is_empty(),
        "remote actions are not guest-emitted ABI actions"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_expiry_before_adapter_on_both_listeners() {
    for (seed, reference) in [(221, false), (222, true)] {
        let mut env = action_env(seed, reference).await;
        let mut request = remote_action(&mut env, 910);
        let now = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap()
            .lock()
            .unwrap()
            .supervised_now()
            .unwrap();
        request["params"]["action"]["deadline"] = json!(now + 100_000);
        let operation = request["correlation_id"].as_str().unwrap().to_owned();
        let result = env.call(request.clone()).await;
        assert_eq!(result["result"]["accepted"], false, "{result}");
        assert_eq!(result["result"]["error"]["code"], "deadline_exceeded");
        env.restart_handler().await;
        assert_eq!(env.call(request).await, result);
        let receipt = env.request("hub.receipt", json!({"operation_id":operation}));
        assert_eq!(
            env.call(receipt).await["result"]["error"]["code"],
            "deadline_exceeded"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_unknown_effect_restart_on_both_listeners() {
    for (seed, reference, accepted) in [
        (223, false, false),
        (224, true, false),
        (225, false, true),
        (226, true, true),
    ] {
        let mut env = action_env(seed, reference).await;
        let mut adapter = Adapter::start(&env);
        let request = remote_action(&mut env, 920);
        let retry = request.clone();
        let operation = request["correlation_id"].as_str().unwrap().to_owned();
        let session = env.session.clone();
        let call = tokio::spawn(async move { session.request(request).await });
        let act = tokio::task::block_in_place(|| adapter.act());
        let action = &act["body"]["action"];
        if accepted {
            adapter.send("accept", json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true}));
            assert_eq!(call.await.unwrap().unwrap()["result"]["accepted"], true);
        } else {
            call.abort();
            let _ = call.await;
        }
        tokio::task::block_in_place(|| adapter.close());
        env.restart_handler().await;
        let receipt = env.request("hub.receipt", json!({"operation_id":operation}));
        let receipt = env.call(receipt).await;
        assert_eq!(receipt["result"]["state"], "failed", "{receipt}");
        assert_eq!(receipt["result"]["error"]["code"], "unavailable");
        assert!(
            receipt["result"]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Unknown adapter effect")
        );
        let result = env.call(retry).await;
        if accepted {
            assert_eq!(result["result"]["accepted"], true);
        } else {
            assert_eq!(result["error"]["code"], "unavailable");
        }
        let service = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        let locked = service.lock().unwrap();
        let outcome = locked.incoming_action_outcome(&operation);
        if accepted {
            assert_eq!(outcome.unwrap()["status"], "failed");
        } else {
            assert!(outcome.is_none(), "no invented adapter admission/outcome");
        }
    }
}
