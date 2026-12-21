//! Synthetic retention check. This does not exercise native /data, /logs, trace or Git.
#![cfg(unix)]
use coglet_llm::{
    Admission, Gateway, Provider, Route,
    broker_secrets::{BrokerSecret, TokenBrokerStore},
    http::{Api, HttpConfig, HttpProvider},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Success,
    Rejected,
    Ambiguous,
    Timeout,
    Reflected,
    AwsError,
    AwsTimeout,
}

struct Pool {
    endpoint: String,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Pool {
    fn new(mode: Mode, canary: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/messages", listener.local_addr().unwrap());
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
                    Err(_) => panic!("pool accept failed"),
                };
                h.fetch_add(1, Ordering::SeqCst);
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0; 1024];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0, "incomplete request");
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|v| v == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&raw[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.strip_prefix("content-length: ")
                                    .map(|v| v.parse().unwrap())
                            })
                            .unwrap();
                        if raw.len() >= pos + 4 + len {
                            // Credentials are checked in memory, never saved as an artifact.
                            assert!(
                                headers.contains(&format!("x-api-key: {}", canary.to_lowercase())),
                                "AWS canary did not reach configured pool"
                            );
                            let body: serde_json::Value =
                                serde_json::from_slice(&raw[pos + 4..pos + 4 + len]).unwrap();
                            assert_eq!(body["model"], "subscription-model");
                            assert!(!body.to_string().contains(&canary));
                            break;
                        }
                    }
                }
                let (status, body) = match mode {
                    Mode::Rejected => (401, json!({"error":{"message":canary}}).to_string()),
                    Mode::Ambiguous => (503, json!({"error":{"message":canary}}).to_string()),
                    Mode::Reflected => (200, json!({"content":[{"type":"text","text":canary}],"usage":{"input_tokens":2,"output_tokens":1}}).to_string()),
                    Mode::Timeout => {
                        // A real connection with a partial credential-bearing error body.
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\n{canary}");
                        std::thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                    _ => (200, json!({"content":[{"type":"text","text":"synthetic answer"}],"usage":{"input_tokens":2,"output_tokens":1}}).to_string()),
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
    fn finish(mut self) -> usize {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
        self.hits.load(Ordering::SeqCst)
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            join.join().unwrap();
        }
    }
}

fn scan(root: &Path, canary: &str) -> Vec<PathBuf> {
    let mut scanned = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scanned.extend(scan(&path, canary));
        } else {
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes.windows(canary.len()).any(|v| v == canary.as_bytes()),
                "secret retained in {}",
                path.display()
            );
            scanned.push(path);
        }
    }
    scanned.sort();
    scanned
}

#[test]
fn secret_store_values_absent_from_retained_artifacts() {
    // Unique, synthetic key; never an environment credential or paid endpoint.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let canary = format!("synthetic-host-key-{}-{unique}", std::process::id());
    let root = std::env::temp_dir().join(format!(
        "gateway-driver-retention-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let executable = root.join("fake-broker");
    // The fake creates the key at execution, never embeds its contiguous value.
    std::fs::write(
        &executable,
        r##"#!/bin/sh
left=$1
right=$2
count=$3
mode=$4
shift 4
[ "$1 $2 $3" = 'exec --scope user/coglet-pool-llm-token' ] || exit 8
printf . >> "$count"
printf '%s%s' "$left" "$right" >&2
case "$mode" in
  AwsError) printf '%s%s' "$left" "$right"; exit 1 ;;
  AwsTimeout) exec sleep 2 ;;
esac
shift 6
COGLET_POOL_LLM_TOKEN="$left$right" exec "$@"
"##,
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let coglet = format!("coglet:{}", "a".repeat(64));
    let request = json!({"id":"1".repeat(32),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"subscription","input":{"prompt":"synthetic query"}});
    let routes = || {
        BTreeMap::from([(
            "subscription".into(),
            Route {
                provider: "subscription-pool-only".into(),
                ceiling: 1144,
            },
        )])
    };
    let mut all_scanned = Vec::new();
    for mode in [
        Mode::Success,
        Mode::Rejected,
        Mode::Ambiguous,
        Mode::Timeout,
        Mode::Reflected,
        Mode::AwsError,
        Mode::AwsTimeout,
    ] {
        let dir = root.join(format!("{mode:?}"));
        std::fs::create_dir(&dir).unwrap();
        let count = dir.join("aws-lookups.txt");
        let (left, right) = canary.split_at(canary.len() / 2);
        let store = TokenBrokerStore::with_executable(
            BTreeMap::from([(
                "host/pool".into(),
                BrokerSecret::new("user/coglet-pool-llm-token", "COGLET_POOL_LLM_TOKEN"),
            )]),
            if matches!(mode, Mode::AwsTimeout) {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(2)
            },
            executable.clone().into_os_string(),
            vec![
                left.into(),
                right.into(),
                count.clone().into_os_string(),
                format!("{mode:?}").into(),
            ],
        )
        .unwrap();
        std::fs::write(dir.join("secret-store-debug.txt"), format!("{store:?}")).unwrap();
        let pool = Pool::new(mode, canary.clone());
        // The sole route is the configured literal-loopback subscription pool.
        // There is no direct endpoint and therefore no fallback path.
        let mut provider = HttpProvider::new(
            HttpConfig {
                api: Api::Anthropic,
                endpoint: pool.endpoint.clone(),
                model: "subscription-model".into(),
                secret_name: "host/pool".into(),
                max_output_tokens: 10,
                max_prompt_bytes: 100,
                input_micro_per_token: 1,
                output_micro_per_token: 2,
                timeout: if matches!(mode, Mode::Timeout) {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(2)
                },
                chat: Default::default(),
            },
            store,
        )
        .unwrap();
        assert_eq!(provider.required_ceiling(), 1144);
        let path = dir.join("gateway.sqlite");
        let mut gateway = Gateway::open(&path, routes()).unwrap();
        gateway.set_budget(&coglet, 1144).unwrap();
        gateway
            .enqueue(
                Admission {
                    coglet: &coglet,
                    llm_complete_granted: true,
                    llm_chat_granted: false,
                },
                &request,
            )
            .unwrap();
        let result = gateway.dispatch_next_checked(
            |call| {
                assert_eq!(call.coglet, coglet);
                assert_eq!(call.provider, "subscription-pool-only");
                Ok(())
            },
            |call| provider.complete(call),
        );
        std::fs::write(dir.join("dispatch-result.txt"), format!("{result:?}")).unwrap();
        all_scanned.extend(scan(&dir, &canary));
        let uncertain = matches!(mode, Mode::Ambiguous | Mode::Timeout | Mode::Reflected);
        assert_eq!(result.is_err(), uncertain, "{mode:?}");
        if !uncertain {
            let bytes = gateway
                .replay(&coglet, request["id"].as_str().unwrap())
                .unwrap();
            std::fs::write(dir.join("reply.cbor"), bytes).unwrap();
            let delivery = gateway
                .reply_delivery(
                    &coglet,
                    request["id"].as_str().unwrap(),
                    &coglet,
                    &"d".repeat(32),
                    1,
                    1,
                )
                .unwrap();
            std::fs::write(
                dir.join("delivery-intent.json"),
                serde_json::to_vec(&delivery.message).unwrap(),
            )
            .unwrap();
            // This test deliberately does not fabricate an authoritative inbox line.
            assert!(
                gateway
                    .replay_inbox(&coglet, request["id"].as_str().unwrap())
                    .is_err()
            );
        }
        let before = gateway.ledger(&coglet).unwrap();
        assert_eq!(before.reserved, if uncertain { 1144 } else { 0 });
        assert_eq!(
            before.spent,
            if matches!(mode, Mode::Success) { 4 } else { 0 }
        );
        // Hold a reader across gateway restart so real SQLite WAL/SHM survive.
        let reader = rusqlite::Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT * FROM requests;")
            .unwrap();
        assert!(
            std::fs::metadata(dir.join("gateway.sqlite-wal"))
                .unwrap()
                .len()
                > 0
        );
        all_scanned.extend(scan(&dir, &canary));
        drop(gateway);
        let mut restarted = Gateway::open(&path, routes()).unwrap();
        assert_eq!(restarted.ledger(&coglet).unwrap(), before);
        assert!(
            !restarted
                .dispatch_next_checked(
                    |_| panic!("restart redispatched authority check"),
                    |_| panic!("restart repeated provider I/O")
                )
                .unwrap()
        );
        std::fs::write(
            dir.join("restart-ledger.txt"),
            format!("{:?}", restarted.ledger(&coglet).unwrap()),
        )
        .unwrap();
        all_scanned.extend(scan(&dir, &canary));
        assert_eq!(
            std::fs::read_to_string(&count).unwrap(),
            ".",
            "exactly one broker lookup, no fallback/retry"
        );
        let hits = pool.finish();
        assert_eq!(
            hits,
            if matches!(mode, Mode::AwsError | Mode::AwsTimeout) {
                0
            } else {
                1
            }
        );
        drop(restarted);
        drop(reader);
    }
    // Scan all artifacts actually created, including the fake executable; its
    // source has no canary literal. No claim about artifacts not created here.
    all_scanned.extend(scan(&root, &canary));
    all_scanned.sort();
    all_scanned.dedup();
    assert!(
        all_scanned
            .iter()
            .any(|p| p.extension().is_some_and(|v| v == "sqlite"))
    );
    assert!(
        all_scanned
            .iter()
            .any(|p| p.to_string_lossy().ends_with("sqlite-wal"))
    );
    assert!(
        all_scanned
            .iter()
            .any(|p| p.to_string_lossy().ends_with("sqlite-shm"))
    );
    let manifest = json!({
        "scope":"gateway/provider-only; no native data/log/trace/Git claim",
        "modes":7,
        "scanned_paths":all_scanned.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(),
        "wal_shm_note":"scanned live before/after restart; SQLite may remove them on last close"
    });
    std::fs::write(
        root.join("retention-scan.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    all_scanned.extend(scan(&root, &canary));
    all_scanned.sort();
    all_scanned.dedup();
    eprintln!(
        "retention proof: 7 modes, {} distinct artifact paths, live SQLite/WAL/SHM scanned before/after restart; no native /data, /logs, trace or Git scan",
        all_scanned.len()
    );
    if std::env::var_os("COGLET_RETAIN_SYNTHETIC_ARTIFACTS").is_some() {
        eprintln!("synthetic retained artifact root: {}", root.display());
    } else {
        std::fs::remove_dir_all(root).unwrap();
    }
}
