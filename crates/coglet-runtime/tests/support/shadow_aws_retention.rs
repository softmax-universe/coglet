//! Native/process retention: real cogletd + compiled product guest + dispatch-time
//! fake AWS + loopback pool, fenced by the production current-Authority adapter.
use super::*;
#[path = "shadow_pool_authority.rs"]
mod authority_tests;
#[path = "shadow_secret_rotation.rs"]
mod rotation_tests;
use coglet_llm::broker_secrets::{BrokerSecret, TokenBrokerStore};
use std::os::unix::fs::PermissionsExt;

#[derive(Clone, Copy, Debug)]
enum Mode {
    Success,
    Rejected,
    Timeout,
    Reflected,
    AwsError,
    AwsTimeout,
}

fn inspect(label: &str, bytes: &[u8], canary: &str) {
    for needle in [canary.as_bytes().to_vec(), hex::encode(canary).into_bytes()] {
        let count = |raw: &[u8]| raw.windows(needle.len()).filter(|w| *w == needle).count();
        let before = count(bytes);
        let mut probe = bytes.to_vec();
        probe.extend_from_slice(&needle);
        assert_eq!(count(&probe), before + 1, "scan coverage: {label}");
        assert_eq!(before, 0, "native retained canary: {label}");
    }
}
fn scan(root: &Path, canary: &str, count: &mut usize) {
    for item in std::fs::read_dir(root).unwrap() {
        let path = item.unwrap().path();
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.file_type().is_symlink());
        if metadata.is_dir() {
            scan(&path, canary, count);
        } else {
            assert!(metadata.is_file());
            inspect(
                &path.display().to_string(),
                &std::fs::read(&path).unwrap(),
                canary,
            );
            *count += 1;
        }
    }
}

struct Pool {
    endpoint: String,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Pool {
    fn start(mode: Mode, canary: String) -> Self {
        Self::with_hook(mode, canary, None)
    }
    fn with_hook(mode: Mode, canary: String, hook: Option<Box<dyn FnOnce() + Send>>) -> Self {
        Self::with_canaries(mode, vec![canary], hook)
    }
    fn with_canaries(
        mode: Mode,
        canaries: Vec<String>,
        mut hook: Option<Box<dyn FnOnce() + Send>>,
    ) -> Self {
        assert!(!canaries.is_empty());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/complete", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, s) = (hits.clone(), stop.clone());
        let join = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("pool accept: {e}"),
                };
                let canary = &canaries[h.load(Ordering::SeqCst).min(canaries.len() - 1)];
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|b| b == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&raw[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .unwrap()
                            .parse()
                            .unwrap();
                        if raw.len() >= pos + 4 + len {
                            assert!(
                                headers.contains(&format!(
                                    "authorization: bearer {}",
                                    canary.to_lowercase()
                                )),
                                "pool must receive dispatch-time AWS value"
                            );
                            assert!(
                                !raw[pos + 4..]
                                    .windows(canary.len())
                                    .any(|w| w == canary.as_bytes())
                            );
                            break;
                        }
                    }
                }
                h.fetch_add(1, Ordering::SeqCst);
                if let Some(hook) = hook.take() {
                    hook();
                }
                let (status,body) = match mode {
                    Mode::Success => (200, json!({"choices":[{"message":{"content":"{\"text\":\"Synthetic native answer\",\"expression\":\"neutral\"}"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1}}).to_string()),
                    Mode::Reflected => (200, json!({"choices":[{"message":{"content":canary},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1}}).to_string()),
                    Mode::AwsError | Mode::AwsTimeout => panic!("AWS refusal cannot reach the pool"),
                    Mode::Rejected => (401, json!({"error":{"message":canary}}).to_string()),
                    Mode::Timeout => {
                        let _ = write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\n{canary}");
                        std::thread::sleep(Duration::from_millis(300)); continue;
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            endpoint,
            hits,
            stop,
            join: Some(join),
        }
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_shadow_aws_pool_retention_success_error_timeout_restart() {
    tokio::time::timeout(Duration::from_secs(900), exercise())
        .await
        .expect("native retention exceeded explicit bound");
}

async fn exercise() {
    for (index, mode) in [
        Mode::Success,
        Mode::Rejected,
        Mode::Timeout,
        Mode::Reflected,
        Mode::AwsError,
        Mode::AwsTimeout,
    ]
    .into_iter()
    .enumerate()
    {
        let mut shadow = Shadow::start(0xb1 + index as u8).await;
        let canary = format!("synthetic-native-canary-{}-{index}", shadow.coglet);
        let pool = Pool::start(mode, canary.clone());
        let exe = shadow.root.join("fixture-broker");
        // Split synthetic bytes in argv, so the host-only fixture does not
        // plant a complete canary in the retained executable itself.
        std::fs::write(&exe, "#!/bin/sh\nleft=$1; right=$2; count=$3; shift 3\n[ \"$1 $2 $3\" = 'exec --scope user/coglet-pool-llm-token' ] || exit 8\nprintf . >> \"$count\"\nshift 6\nCOGLET_POOL_LLM_TOKEN=\"$left$right\" exec \"$@\"\n").unwrap();
        if matches!(mode, Mode::AwsError | Mode::AwsTimeout) {
            let tail = if matches!(mode, Mode::AwsError) {
                "printf '%s%s' \"$left\" \"$right\" >&2; exit 1"
            } else {
                "printf '{'; exec sleep 5"
            };
            std::fs::write(
                &exe,
                format!("#!/bin/sh\nleft=$1; right=$2; count=$3\nprintf . >> \"$count\"\n{tail}\n"),
            )
            .unwrap();
        }
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let count_path = shadow.root.join("aws-count");
        let split = canary.len() / 2;
        let store = TokenBrokerStore::with_executable(
            BTreeMap::from([(
                "host/pool".into(),
                BrokerSecret::new("user/coglet-pool-llm-token", "COGLET_POOL_LLM_TOKEN"),
            )]),
            Duration::from_secs(2),
            exe.into_os_string(),
            vec![
                canary[..split].into(),
                canary[split..].into(),
                count_path.clone().into_os_string(),
            ],
        )
        .unwrap();
        let mut provider = tokio::task::block_in_place(|| {
            let p = shadow
                .llm_authority()
                .pool(
                    HttpConfig {
                        api: Api::OpenAi,
                        endpoint: pool.endpoint.clone(),
                        model: "fixture-pool".into(),
                        secret_name: "host/pool".into(),
                        max_output_tokens: 64,
                        max_prompt_bytes: 4096,
                        input_micro_per_token: 1,
                        output_micro_per_token: 2,
                        timeout: Duration::from_millis(150),
                        chat: Default::default(),
                    },
                    store,
                    "subscription-pool-only".into(),
                )
                .unwrap();
            Blocking {
                ceiling: p.required_ceiling(),
                inner: Some(Box::new(p)),
            }
        });
        let gateway_path = shadow.root.join("gateway.db");
        let mut gateway = Gateway::open(
            &gateway_path,
            BTreeMap::from([(
                "small".into(),
                Route {
                    provider: "subscription-pool-only".into(),
                    ceiling: provider.required_ceiling(),
                },
            )]),
        )
        .unwrap();
        gateway.set_budget(&shadow.coglet, 100_000).unwrap();
        shadow
            .deliver(turn_message(
                &shadow.router,
                1,
                turn(
                    DEVICE,
                    DEVICE,
                    UTTERANCE,
                    "[probe] synthetic native retention",
                ),
            ))
            .await;
        let step = shadow.step().await;
        let record = shadow.record(step).await;
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]));
        let coglet = shadow.coglet.clone();
        let router = shadow.router.clone();
        let trace = shadow.config["targets"][&coglet]["native_schedule"]["trace_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let target = StepTarget {
            coglet: &coglet,
            router: &router,
            target: DEVICE,
            trace: &trace,
            step,
            seq_floor: 1000,
        };
        let ids;
        {
            let authority = shadow.llm_authority();
            let mut link = authority.receiver(Link {
                shadow: &mut shadow,
                handle: tokio::runtime::Handle::current(),
                restart_before_confirmation: true,
            });
            ids = gateway.bind_step(&target, &record, &mut link).unwrap();
            assert_eq!(ids.len(), 1);
            let report = gateway.pump(now_ms(), &mut link, &mut provider).unwrap();
            match mode {
                Mode::Timeout | Mode::Reflected => assert_eq!(report.uncertain, ids, "{report:?}"),
                _ => assert_eq!(report.confirmed, ids, "{report:?}"),
            }
        }
        assert_eq!(
            pool.hits.load(Ordering::SeqCst),
            usize::from(!matches!(mode, Mode::AwsError | Mode::AwsTimeout))
        );
        assert_eq!(std::fs::read(&count_path).unwrap(), b".");
        for (_, raw) in record["output_files"].as_object().unwrap() {
            inspect(
                "decoded native output",
                &hex::decode(raw.as_str().unwrap()).unwrap(),
                &canary,
            );
        }
        for required in [
            "gateway.db",
            "gateway.db-wal",
            "gateway.db-shm",
            "child.log",
        ] {
            assert!(
                shadow.root.join(required).is_file(),
                "native scan must cover {required}"
            );
        }
        assert!(
            std::fs::read_dir(shadow.root.join("wal"))
                .unwrap()
                .next()
                .is_some(),
            "runtime WAL coverage"
        );
        let mut scanned = 0;
        scan(&shadow.root, &canary, &mut scanned);
        assert!(scanned > 5);
        drop(gateway);
        shadow.restart().await;
        let mut gateway = Gateway::open(
            &gateway_path,
            BTreeMap::from([(
                "small".into(),
                Route {
                    provider: "subscription-pool-only".into(),
                    ceiling: provider.required_ceiling(),
                },
            )]),
        )
        .unwrap();
        {
            let mut link = Link {
                shadow: &mut shadow,
                handle: tokio::runtime::Handle::current(),
                restart_before_confirmation: false,
            };
            gateway.bind_step(&target, &record, &mut link).unwrap();
            let report = gateway.pump(now_ms(), &mut link, &mut provider).unwrap();
            assert!(report.dispatched.is_empty(), "restart must not redispatch");
        }
        assert_eq!(
            pool.hits.load(Ordering::SeqCst),
            usize::from(!matches!(mode, Mode::AwsError | Mode::AwsTimeout))
        );
        assert_eq!(std::fs::read(&count_path).unwrap(), b".");
        // Independent replay below has no provider or gateway available.
        drop(gateway);
        drop(provider);
        drop(pool);
        scan(&shadow.root, &canary, &mut scanned);
        // Only settled replies can produce a settled archive. Timeout retains
        // the outstanding request; do not invent a terminal trace for it.
        if !matches!(mode, Mode::Timeout | Mode::Reflected) {
            let final_step = shadow.step().await;
            let trace = replay::final_trace(&shadow, final_step).await;
            let imported = coglet_runtime::Runtime::import_trace(&trace).unwrap();
            assert_eq!(
                imported.archive_state().unwrap()["pending_actions"],
                json!([])
            );
            for (digest, raw) in trace["blobs"].as_object().unwrap() {
                inspect(
                    digest,
                    &hex::decode(raw.as_str().unwrap()).unwrap(),
                    &canary,
                );
            }
            let records = trace["records"].as_array().unwrap();
            assert_eq!(records.len(), 2);
            for record in records {
                assert_eq!(record["actions"], json!([]));
            }
            let setup = replay::initial_setup(&trace);
            shadow.child.kill_and_wait();
            let mut runtime = coglet_runtime::Runtime::from_fixture(&setup).unwrap();
            let mut engine = coglet_runtime::NativeEngine::new(
                fast_loop_wasm().to_vec(),
                &setup["manifest"]["budgets"],
                33_554_432,
                262_144,
            )
            .unwrap();
            let hashes = runtime.replay(records, &mut engine).unwrap();
            assert_eq!(hashes.len(), 2);
            assert_eq!(
                hashes.last().unwrap(),
                trace["final_hash"].as_str().unwrap()
            );
            for (record, hash) in records.iter().zip(hashes) {
                let files = serde_json::from_value(record["output_files"].clone()).unwrap();
                assert_eq!(
                    coglet_runtime::Snapshot::new(files)
                        .unwrap()
                        .tree_hash()
                        .unwrap(),
                    hash
                );
            }
        } else {
            shadow.child.kill_and_wait();
        }
        scan(&shadow.root, &canary, &mut scanned);
        eprintln!(
            "native retention {mode:?}: {scanned} raw retained streams + decoded output, positive raw/hex probes, zero canary/actions; current local receiver Authority"
        );
    }
}
