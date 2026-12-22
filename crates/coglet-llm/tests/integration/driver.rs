//! Production outbox driver over a real loopback TCP pool and a fixture AWS CLI that
//! reads a rotating vault file. Synthetic only; no paid call, no private content.
#![cfg(unix)]
use coglet_llm::{
    Gateway, Route,
    broker_secrets::{BrokerSecret, TokenBrokerStore},
    driver::{Receiver, StepTarget},
    http::{Api, HttpConfig, HttpProvider},
    recovery::RequestState,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Success,
    Ambiguous,
    Hang,
}

/// Real TCP pool. Keeps credential-shaped headers only in memory for assertions.
struct Pool {
    endpoint: String,
    hits: Arc<AtomicUsize>,
    keys: Arc<Mutex<Vec<String>>>,
    modes: Arc<Mutex<VecDeque<Mode>>>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Pool {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/messages", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let keys = Arc::new(Mutex::new(Vec::new()));
        let modes = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, k, m, s) = (hits.clone(), keys.clone(), modes.clone(), stop.clone());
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
                stream.set_nonblocking(false).unwrap();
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
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .map(|v| v.parse().unwrap())
                            })
                            .unwrap();
                        if raw.len() >= pos + 4 + len {
                            let key = headers
                                .lines()
                                .find_map(|l| l.strip_prefix("x-api-key: "))
                                .unwrap_or("")
                                .to_owned();
                            k.lock().unwrap().push(key);
                            break;
                        }
                    }
                }
                h.fetch_add(1, Ordering::SeqCst);
                let mode = m.lock().unwrap().pop_front().unwrap_or(Mode::Success);
                let (status, body) = match mode {
                    Mode::Success => (
                        200,
                        json!({"content":[{"type":"text","text":"synthetic answer"}],
                            "usage":{"input_tokens":2,"output_tokens":1}})
                        .to_string(),
                    ),
                    Mode::Ambiguous => (503, json!({"error":{"message":"busy"}}).to_string()),
                    Mode::Hang => {
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\n");
                        std::thread::sleep(Duration::from_millis(400));
                        continue;
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} T\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            endpoint,
            hits,
            keys,
            modes,
            stop,
            join: Some(join),
        }
    }
    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// In-memory ordinary `hub.inbox`: dedups by message ID, allocates the index itself.
#[derive(Default)]
struct Inbox {
    granted_calls: Option<usize>, // authorize succeeds this many more times, then denies
    denied: bool,
    fail_deliver: bool,
    hide_line: bool,
    denied_coglets: Vec<String>,
    lines: Vec<Value>,
    delivered: usize,
}
impl Receiver for Inbox {
    fn authorize(&mut self, coglet: &str) -> coglet_llm::Result<()> {
        if self.denied || self.denied_coglets.iter().any(|c| c == coglet) {
            return Err("denied".into());
        }
        if let Some(n) = self.granted_calls.as_mut() {
            if *n == 0 {
                return Err("revoked".into());
            }
            *n -= 1;
        }
        Ok(())
    }
    fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
        if self.fail_deliver {
            return Err("receiver unavailable".into());
        }
        self.delivered += 1;
        if self.lines.iter().any(|m| m["id"] == message["id"]) {
            return Ok(());
        }
        // An unrelated authorized append may precede ours; the receiver picks the index.
        let mut line = message.clone();
        line["index"] = json!(self.lines.len() + 7);
        self.lines.push(line);
        Ok(())
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        if self.hide_line {
            return Ok(None);
        }
        Ok(self.lines.iter().find(|m| m["id"] == id).map(|m| {
            let mut bytes = serde_json::to_vec(m).unwrap();
            bytes.push(b'\n');
            bytes
        }))
    }
}

fn coglet() -> String {
    format!("coglet:{}", "a".repeat(64))
}
fn router() -> String {
    format!("hub:{}", "1".repeat(64))
}
fn request(n: u64) -> Value {
    json!({"id":format!("{n:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete",
        "model":"subscription","input":{"prompt":"synthetic query"}})
}
fn record(requests: &[Value]) -> Value {
    json!({"status":"committed","llm_requests":requests})
}
fn target<'a>(coglet: &'a str, router: &'a str, step: u64) -> StepTarget<'a> {
    StepTarget {
        coglet,
        router,
        target: "device-pin-1",
        trace: "trace-1",
        step,
        seq_floor: 100,
    }
}

struct Rig {
    root: PathBuf,
    vault: PathBuf,
    pool: Pool,
    gateway_path: PathBuf,
    coglet: String,
    router: String,
}
impl Rig {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("coglet-driver-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("fake-broker");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
vault=$1
shift
[ "$1 $2 $3" = 'exec --scope user/coglet-pool-llm-token' ] || exit 8
[ -r "$vault" ] || exit 1
shift 6
COGLET_POOL_LLM_TOKEN="$(cat "$vault")" exec "$@"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let vault = root.join("vault-value");
        std::fs::write(&vault, "rotating-key-one").unwrap();
        Self {
            gateway_path: root.join("gateway.sqlite"),
            pool: Pool::new(),
            vault,
            root,
            coglet: coglet(),
            router: router(),
        }
    }
    fn gateway(&self) -> Gateway {
        let mut g = Gateway::open(
            &self.gateway_path,
            BTreeMap::from([(
                "subscription".to_owned(),
                Route {
                    provider: "subscription-pool-only".into(),
                    ceiling: 1144,
                },
            )]),
        )
        .unwrap();
        g.set_budget(&self.coglet, 100_000).unwrap();
        g
    }
    fn provider(&self) -> HttpProvider<TokenBrokerStore> {
        let exe: PathBuf = self.root.join("fake-broker");
        let store = TokenBrokerStore::with_executable(
            BTreeMap::from([(
                "host/pool".into(),
                BrokerSecret::new("user/coglet-pool-llm-token", "COGLET_POOL_LLM_TOKEN"),
            )]),
            Duration::from_secs(2),
            exe.into_os_string(),
            vec![self.vault.clone().into_os_string()],
        )
        .unwrap();
        HttpProvider::new(
            HttpConfig {
                api: Api::Anthropic,
                endpoint: self.pool.endpoint.clone(),
                model: "subscription-model".into(),
                secret_name: "host/pool".into(),
                max_output_tokens: 10,
                max_prompt_bytes: 100,
                input_micro_per_token: 1,
                output_micro_per_token: 2,
                timeout: Duration::from_millis(150),
                chat: Default::default(),
            },
            store,
        )
        .unwrap()
    }
    fn state(&self, g: &Gateway, n: u64) -> Option<RequestState> {
        g.request_state(&self.coglet, request(n)["id"].as_str().unwrap())
            .unwrap()
            .map(|r| r.state)
    }
}
impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn driver_delivers_through_pool_with_rotating_vault_and_never_resends_after_restart() {
    let rig = Rig::new("success");
    let mut inbox = Inbox::default();
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let t = target(&rig.coglet, &rig.router, 1);
    let ids = gateway
        .bind_step(&t, &record(&[request(1)]), &mut inbox)
        .unwrap();
    assert_eq!(ids, [request(1)["id"].as_str().unwrap()]);
    // Binding alone admits nothing and calls no provider.
    assert!(rig.state(&gateway, 1).is_none());
    assert_eq!(rig.pool.hits(), 0);
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.confirmed, ids);
    assert_eq!(rig.pool.hits(), 1);
    assert_eq!(rig.pool.keys.lock().unwrap()[0], "rotating-key-one");
    // The recorded line is the receiver-allocated one (index chosen by the receiver).
    let line = gateway
        .replay_inbox(&rig.coglet, request(1)["id"].as_str().unwrap())
        .unwrap();
    let recorded: Value = serde_json::from_slice(&line).unwrap();
    assert_eq!(recorded["index"], 7);
    assert_eq!(recorded["event"]["kind"], "llm.reply");
    assert_eq!(recorded["sender"], rig.router.as_str());
    assert!(recorded["event"]["seq"].as_u64().unwrap() > 100);
    let message_id = recorded["id"].as_str().unwrap().to_owned();
    assert_eq!(message_id.len(), 32);

    // Vault rotation takes effect at the next dispatch; no value is cached.
    std::fs::write(&rig.vault, "rotating-key-two").unwrap();
    let t2 = target(&rig.coglet, &rig.router, 2);
    gateway
        .bind_step(&t2, &record(&[request(2)]), &mut inbox)
        .unwrap();
    let report = gateway.pump(2_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.dispatched, [request(2)["id"].as_str().unwrap()]);
    assert_eq!(rig.pool.keys.lock().unwrap()[1], "rotating-key-two");
    assert_eq!(rig.pool.hits(), 2);

    // Process restart: same database, fresh gateway; the provider and receiver
    // fixtures are reused so their hit counters span the restart.
    drop(gateway);
    let mut gateway = rig.gateway();
    let again = gateway.pump(3_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(again.dispatched.len(), 0);
    assert_eq!(
        rig.pool.hits(),
        2,
        "restart must not call the provider again"
    );
    // Re-binding the same original step is a no-op with the same stable message ID.
    let ids = gateway
        .bind_step(&t, &record(&[request(1)]), &mut inbox)
        .unwrap();
    assert_eq!(ids.len(), 1);
    gateway.pump(4_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(rig.pool.hits(), 2);
    assert_eq!(
        inbox.lines.len(),
        2,
        "one allocated line per original request"
    );
    assert_eq!(
        inbox
            .lines
            .iter()
            .filter(|m| m["id"] == message_id.as_str())
            .count(),
        1
    );
}

#[test]
fn driver_refuses_without_current_authorization_and_revoke_inside_claim_is_never_resent() {
    let rig = Rig::new("revoke");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    // Missing/revoked authority at binding writes nothing.
    let mut denied = Inbox {
        denied: true,
        ..Inbox::default()
    };
    let t = target(&rig.coglet, &rig.router, 1);
    assert_eq!(
        gateway.bind_step(&t, &record(&[request(1)]), &mut denied),
        Err("permission_denied".into())
    );
    let mut inbox = Inbox::default();
    gateway
        .bind_step(&t, &record(&[request(1)]), &mut inbox)
        .unwrap();
    // Revoked before admission: the request stays unadmitted, provider untouched.
    let report = gateway.pump(1_000, &mut denied, &mut provider).unwrap();
    assert_eq!(report.denied.len(), 1);
    assert!(rig.state(&gateway, 1).is_none());
    assert_eq!(rig.pool.hits(), 0);
    // Revoked between admission and claim: stays queued, not claimed, no I/O.
    let mut late = Inbox {
        granted_calls: Some(1),
        ..Inbox::default()
    };
    let report = gateway.pump(2_000, &mut late, &mut provider).unwrap();
    assert_eq!(report.denied.len(), 1);
    assert_eq!(rig.state(&gateway, 1), Some(RequestState::Queued));
    assert_eq!(rig.pool.hits(), 0);
    // Revoked inside the claim: durable claim becomes uncertain; provider untouched.
    let mut race = Inbox {
        granted_calls: Some(1),
        ..Inbox::default()
    };
    let report = gateway.pump(3_000, &mut race, &mut provider).unwrap();
    assert_eq!(report.uncertain.len(), 1, "{report:?}");
    assert_eq!(rig.state(&gateway, 1), Some(RequestState::Uncertain));
    assert_eq!(rig.pool.hits(), 0);
    // Even after the grant returns, an uncertain claim is never resent.
    let report = gateway.pump(4_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.uncertain.len(), 1);
    assert_eq!(rig.pool.hits(), 0);
    assert!(inbox.lines.is_empty());
}

#[test]
fn driver_ambiguous_provider_outcomes_stay_uncertain_and_receiver_failure_retries_same_message() {
    let rig = Rig::new("ambiguous");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut inbox = Inbox::default();
    rig.pool
        .modes
        .lock()
        .unwrap()
        .extend([Mode::Ambiguous, Mode::Success, Mode::Hang]);
    for n in 1..=3 {
        gateway
            .bind_step(
                &target(&rig.coglet, &rig.router, n),
                &record(&[request(n)]),
                &mut inbox,
            )
            .unwrap();
    }
    inbox.fail_deliver = true;
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(rig.pool.hits(), 3);
    assert_eq!(
        report.uncertain.len(),
        2,
        "503 and timeout hold full reservation"
    );
    assert_eq!(report.dispatched.len(), 1);
    assert_eq!(report.pending_delivery.len(), 1);
    let ledger = gateway.ledger(&rig.coglet).unwrap();
    assert_eq!(ledger.reserved, 2 * 1144);
    // Receiver returns: the SAME intent is delivered once; nothing is re-dispatched.
    inbox.fail_deliver = false;
    let report = gateway.pump(2_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.confirmed.len(), 1);
    assert_eq!(report.uncertain.len(), 2);
    assert_eq!(rig.pool.hits(), 3, "no automatic retry or resend");
    assert_eq!(inbox.lines.len(), 1);
}

#[test]
fn driver_vault_failure_is_definitive_rejection_without_provider_io() {
    let rig = Rig::new("vault");
    std::fs::remove_file(&rig.vault).unwrap();
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut inbox = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut inbox,
        )
        .unwrap();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.confirmed.len(), 1);
    assert_eq!(rig.pool.hits(), 0);
    assert_eq!(inbox.lines[0]["event"]["payload"]["status"], "failed");
    assert_eq!(gateway.ledger(&rig.coglet).unwrap().spent, 0);
    assert_eq!(gateway.ledger(&rig.coglet).unwrap().reserved, 0);
}

#[test]
fn driver_bindings_are_immutable_and_conflicting_rebinds_are_refused() {
    let rig = Rig::new("binding");
    let mut gateway = rig.gateway();
    let mut inbox = Inbox::default();
    let t = target(&rig.coglet, &rig.router, 1);
    gateway
        .bind_step(&t, &record(&[request(1)]), &mut inbox)
        .unwrap();
    for other in [
        StepTarget { step: 2, ..t },
        StepTarget {
            trace: "trace-2",
            ..t
        },
        StepTarget {
            target: "device-pin-2",
            ..t
        },
    ] {
        assert_eq!(
            gateway.bind_step(&other, &record(&[request(1)]), &mut inbox),
            Err("binding conflict".into())
        );
    }
    let mut changed = request(1);
    changed["input"]["prompt"] = json!("different");
    assert_eq!(
        gateway.bind_step(&t, &record(&[changed]), &mut inbox),
        Err("binding conflict".into())
    );
    let sql = rusqlite::Connection::open(&rig.gateway_path).unwrap();
    for stmt in [
        "UPDATE driver_bindings SET step=9",
        "DELETE FROM driver_bindings",
        "INSERT OR REPLACE INTO driver_bindings(coglet,id,router,target,trace,step,request,message_id,seq_floor) \
         SELECT coglet,id,router,target,trace,9,request,message_id,seq_floor+1 FROM driver_bindings",
        // Fresh request and message IDs, but an existing ordinal.
        "INSERT OR REPLACE INTO driver_bindings(ordinal,coglet,id,router,target,trace,step,request,message_id,seq_floor) \
         SELECT ordinal,coglet,'f'||substr(id,2),'hub:other','evil',trace,9,request,'f'||substr(message_id,2),999 FROM driver_bindings",
        // Fresh request ID, but an existing (router,message_id).
        "INSERT OR REPLACE INTO driver_bindings(coglet,id,router,target,trace,step,request,message_id,seq_floor) \
         SELECT coglet,'f'||substr(id,2),router,target,trace,9,request,message_id,seq_floor+7 FROM driver_bindings",
    ] {
        assert!(sql.execute(stmt, []).is_err(), "{stmt}");
    }
    // Allocated source sequences are immutable and strictly increasing per router.
    let mut provider = rig.provider();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.confirmed.len(), 1, "{report:?}");
    for stmt in [
        "UPDATE driver_sequences SET seq=seq+1",
        "DELETE FROM driver_sequences",
        "INSERT OR REPLACE INTO driver_sequences(router,seq,coglet,id) SELECT router,seq,coglet,'f'||substr(id,2) FROM driver_sequences",
        "INSERT OR REPLACE INTO driver_sequences(router,seq,coglet,id) SELECT router,seq+5,coglet,id FROM driver_sequences",
        "INSERT INTO driver_sequences(router,seq,coglet,id) SELECT router,seq-1,coglet,'f'||substr(id,2) FROM driver_sequences",
    ] {
        assert!(sql.execute(stmt, []).is_err(), "{stmt}");
    }
}

fn other_coglet() -> String {
    format!("coglet:{}", "b".repeat(64))
}

#[test]
fn driver_never_trusts_an_existing_row_and_never_claims_unbound_rows() {
    let rig = Rig::new("exact");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut inbox = Inbox::default();
    let admission = || coglet_llm::Admission {
        coglet: &rig.coglet,
        llm_complete_granted: true,
        llm_chat_granted: false,
    };
    // An unrelated queued row (never bound) and a row with the same ID as a committed
    // request but different bytes were enqueued by someone else first.
    gateway.enqueue(admission(), &request(9)).unwrap();
    gateway.enqueue(admission(), &request(1)).unwrap();
    let mut changed = request(1);
    changed["input"]["prompt"] = json!("different bytes");
    let t = target(&rig.coglet, &rig.router, 1);
    gateway
        .bind_step(&t, &record(&[changed, request(2)]), &mut inbox)
        .unwrap();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    let id1 = request(1)["id"].as_str().unwrap().to_owned();
    let id2 = request(2)["id"].as_str().unwrap().to_owned();
    assert_eq!(report.conflicts, [id1]);
    assert_eq!(report.dispatched, [id2.as_str()], "{report:?}");
    assert_eq!(report.confirmed, [id2]);
    assert_eq!(
        rig.pool.hits(),
        1,
        "only the exact bound request reached the pool"
    );
    assert_eq!(rig.state(&gateway, 9), Some(RequestState::Queued));
    assert_eq!(rig.state(&gateway, 1), Some(RequestState::Queued));
    assert_eq!(inbox.lines.len(), 1);
}

#[test]
fn driver_revoked_coglet_does_not_block_an_authorized_coglet() {
    let rig = Rig::new("isolation");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let second = other_coglet();
    gateway.set_budget(&second, 100_000).unwrap();
    let mut inbox = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut inbox,
        )
        .unwrap();
    gateway
        .bind_step(
            &target(&second, &rig.router, 2),
            &record(&[request(2)]),
            &mut inbox,
        )
        .unwrap();
    let mut revoked = Inbox {
        denied_coglets: vec![rig.coglet.clone()],
        ..Inbox::default()
    };
    let report = gateway.pump(1_000, &mut revoked, &mut provider).unwrap();
    assert_eq!(report.denied, [request(1)["id"].as_str().unwrap()]);
    assert_eq!(report.confirmed, [request(2)["id"].as_str().unwrap()]);
    assert_eq!(rig.pool.hits(), 1);
    assert!(
        rig.state(&gateway, 1).is_none(),
        "revoked coglet stays unadmitted"
    );
    // The grant returns: the earlier request proceeds exactly once.
    let report = gateway
        .pump(2_000, &mut Inbox::default(), &mut provider)
        .unwrap();
    assert_eq!(report.dispatched, [request(1)["id"].as_str().unwrap()]);
    assert_eq!(rig.pool.hits(), 2);
}

#[test]
fn driver_confirmation_requires_the_receiver_allocated_line() {
    let rig = Rig::new("confirm");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut inbox = Inbox {
        hide_line: true,
        ..Inbox::default()
    };
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut inbox,
        )
        .unwrap();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.pending_delivery.len(), 1);
    assert!(report.confirmed.is_empty());
    let id = request(1)["id"].as_str().unwrap().to_owned();
    assert!(
        gateway.replay_inbox(&rig.coglet, &id).is_err(),
        "no recorded line before the receiver allocates one"
    );
    assert!(matches!(
        rig.state(&gateway, 1),
        Some(RequestState::DeliveryIntent { .. })
    ));
    inbox.hide_line = false;
    let report = gateway.pump(2_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.confirmed, [id]);
    assert_eq!(rig.pool.hits(), 1);
    assert_eq!(inbox.lines.len(), 1);
}

use coglet_llm::Provider;

fn adm(coglet: &str) -> coglet_llm::Admission<'_> {
    coglet_llm::Admission {
        coglet,
        llm_complete_granted: true,
        llm_chat_granted: false,
    }
}

#[test]
fn driver_contains_per_binding_failures_and_bind_refuses_unusable_bindings() {
    let rig = Rig::new("contain");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let second = other_coglet();
    gateway.set_budget(&second, 100_000).unwrap();
    gateway.set_rate_limit(&rig.coglet, 1, 60_000).unwrap();
    let mut inbox = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1), request(2)]),
            &mut inbox,
        )
        .unwrap();
    gateway
        .bind_step(
            &target(&second, &rig.router, 2),
            &record(&[request(3)]),
            &mut inbox,
        )
        .unwrap();
    let id = |n: u64| request(n)["id"].as_str().unwrap().to_owned();
    // A's second request exceeds A's rate limit; that never stops B or A's first.
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.rejected, [id(2)], "{report:?}");
    assert_eq!(report.confirmed, [id(1), id(3)], "{report:?}");
    assert_eq!(rig.pool.hits(), 2);
    // After the window the rejected request is admitted and delivered exactly once.
    let report = gateway.pump(70_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.confirmed, [id(2)], "{report:?}");
    assert_eq!(rig.pool.hits(), 3);

    // Unusable bindings are refused before they become immutable custody.
    let t = target(&rig.coglet, &rig.router, 5);
    let mut unrouted = request(10);
    unrouted["model"] = json!("nope");
    let mut wrong_cap = request(11);
    wrong_cap["capability"] = json!("llm.other");
    for bad in [unrouted, wrong_cap] {
        assert!(gateway.bind_step(&t, &record(&[bad]), &mut inbox).is_err());
    }
    let bad_router = StepTarget {
        router: "not-a-hub-id",
        ..target(&rig.coglet, &rig.router, 6)
    };
    assert!(
        gateway
            .bind_step(&bad_router, &record(&[request(12)]), &mut inbox)
            .is_err()
    );
    let bad_coglet = target("not-a-coglet", &rig.router, 7);
    assert!(
        gateway
            .bind_step(&bad_coglet, &record(&[request(13)]), &mut inbox)
            .is_err()
    );
    // None of them left a binding: the next pump has nothing new to do or fail on.
    let report = gateway.pump(80_000, &mut inbox, &mut provider).unwrap();
    assert!(
        report.rejected.is_empty() && report.dispatched.is_empty(),
        "{report:?}"
    );
    assert_eq!(rig.pool.hits(), 3);
}

#[test]
fn driver_conflict_on_one_coglet_does_not_skip_the_same_id_of_another() {
    let rig = Rig::new("sameid");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let second = other_coglet();
    gateway.set_budget(&second, 100_000).unwrap();
    let mut changed = request(1);
    changed["input"]["prompt"] = json!("different bytes");
    gateway.enqueue(adm(&rig.coglet), &request(1)).unwrap();
    let mut inbox = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[changed]),
            &mut inbox,
        )
        .unwrap();
    gateway
        .bind_step(
            &target(&second, &rig.router, 2),
            &record(&[request(1)]),
            &mut inbox,
        )
        .unwrap();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    let id = request(1)["id"].as_str().unwrap().to_owned();
    assert_eq!(report.conflicts, [id.as_str()], "{report:?}");
    assert_eq!(report.confirmed, [id], "{report:?}");
    assert_eq!(
        rig.pool.hits(),
        1,
        "only the second coglet's request was sent"
    );
    assert_eq!(rig.state(&gateway, 1), Some(RequestState::Queued));
}

#[test]
fn driver_refuses_a_foreign_delivery_intent_for_a_bound_request() {
    let rig = Rig::new("foreign");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    gateway.enqueue(adm(&rig.coglet), &request(1)).unwrap();
    assert!(
        gateway
            .dispatch_next_checked(|_| Ok(()), |call| provider.complete(call))
            .unwrap()
    );
    let id = request(1)["id"].as_str().unwrap().to_owned();
    gateway
        .reply_delivery(
            &rig.coglet,
            &id,
            &format!("hub:{}", "2".repeat(64)),
            &"e".repeat(32),
            5,
            1,
        )
        .unwrap();
    let mut inbox = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut inbox,
        )
        .unwrap();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    assert_eq!(report.conflicts, [id]);
    assert_eq!(inbox.delivered, 0, "the foreign message was never appended");
    assert!(report.confirmed.is_empty());
}

#[test]
fn driver_grant_revoked_between_admission_and_claim_does_not_block_another_coglet() {
    let rig = Rig::new("preclaim");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let second = other_coglet();
    gateway.set_budget(&second, 100_000).unwrap();
    let mut inbox = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut inbox,
        )
        .unwrap();
    gateway
        .bind_step(
            &target(&second, &rig.router, 2),
            &record(&[request(2)]),
            &mut inbox,
        )
        .unwrap();
    // First coglet is admitted (queued) while granted, then revoked before its claim.
    gateway.enqueue(adm(&rig.coglet), &request(1)).unwrap();
    let mut revoked = Inbox {
        denied_coglets: vec![rig.coglet.clone()],
        ..Inbox::default()
    };
    let report = gateway.pump(1_000, &mut revoked, &mut provider).unwrap();
    assert_eq!(report.denied, [request(1)["id"].as_str().unwrap()]);
    assert_eq!(report.confirmed, [request(2)["id"].as_str().unwrap()]);
    assert_eq!(rig.state(&gateway, 1), Some(RequestState::Queued));
    assert_eq!(rig.pool.hits(), 1);
}

/// Receiver enforcing the frozen hub rule that admitted events per (target, source)
/// strictly increase in seq. Records every delivery attempt's message ID.
#[derive(Default)]
struct Strict {
    inner: Inbox,
    last: u64,
    refused: usize,
    fail_next: usize,
    attempts: Vec<String>,
}
impl Receiver for Strict {
    fn authorize(&mut self, coglet: &str) -> coglet_llm::Result<()> {
        self.inner.authorize(coglet)
    }
    fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
        self.attempts
            .push(message["id"].as_str().unwrap().to_owned());
        if self.fail_next > 0 {
            self.fail_next -= 1;
            return Err("receiver unavailable".into());
        }
        if self.inner.lines.iter().any(|l| l["id"] == message["id"]) {
            return Ok(());
        }
        let seq = message["event"]["seq"].as_u64().unwrap();
        if seq <= self.last {
            self.refused += 1;
            return Err("stale source seq".into());
        }
        self.last = seq;
        self.inner.deliver(message)
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        self.inner.inbox_line(id)
    }
}

fn reconcile_success(gateway: &mut Gateway, coglet: &str, n: u64) {
    let id = request(n)["id"].as_str().unwrap().to_owned();
    gateway
        .reconcile(
            coglet,
            &id,
            coglet_llm::Completion {
                reply: json!({"request_id":id,"status":"succeeded",
                    "output":{"text":"t","input_tokens":1,"output_tokens":1}}),
                cost: 3,
            },
        )
        .unwrap();
}

/// Review F1 (PR268 comment 7288792779): an earlier request that is uncertain while a
/// later one is delivered must still be deliverable after reconciliation.
#[test]
fn driver_reconciled_earlier_request_is_delivered_after_later_one_in_strict_seq_order() {
    let rig = Rig::new("strict-seq");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut rx = Strict::default();
    rig.pool
        .modes
        .lock()
        .unwrap()
        .extend([Mode::Ambiguous, Mode::Success]);
    for n in 1..=2 {
        gateway
            .bind_step(
                &target(&rig.coglet, &rig.router, n),
                &record(&[request(n)]),
                &mut rx,
            )
            .unwrap();
    }
    let report = gateway.pump(1_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.uncertain, [request(1)["id"].as_str().unwrap()]);
    assert_eq!(report.confirmed, [request(2)["id"].as_str().unwrap()]);
    reconcile_success(&mut gateway, &rig.coglet, 1);
    let report = gateway.pump(2_000, &mut rx, &mut provider).unwrap();
    assert_eq!(
        report.confirmed,
        [request(1)["id"].as_str().unwrap()],
        "{report:?}"
    );
    assert_eq!(rx.refused, 0);
    assert_eq!(rig.pool.hits(), 2);
    let seqs: Vec<u64> = rx
        .inner
        .lines
        .iter()
        .map(|l| l["event"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs.len(), 2);
    assert!(seqs[0] > 100 && seqs[1] > seqs[0], "{seqs:?}");
}

/// A receiver failure holds every later message of that router and the retry carries
/// the same message ID and records the receiver-allocated line.
#[test]
fn driver_receiver_failure_holds_later_messages_and_retries_same_id() {
    let rig = Rig::new("strict-hold");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut rx = Strict {
        fail_next: 1,
        ..Strict::default()
    };
    for n in 1..=2 {
        gateway
            .bind_step(
                &target(&rig.coglet, &rig.router, n),
                &record(&[request(n)]),
                &mut rx,
            )
            .unwrap();
    }
    let report = gateway.pump(1_000, &mut rx, &mut provider).unwrap();
    assert!(report.confirmed.is_empty(), "{report:?}");
    assert_eq!(report.pending_delivery.len(), 2, "{report:?}");
    assert_eq!(rx.attempts.len(), 1, "later message must not be attempted");
    let first = rx.attempts[0].clone();
    // Restart: fresh gateway and provider over the same files.
    drop(gateway);
    drop(provider);
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let report = gateway.pump(2_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.confirmed.len(), 2, "{report:?}");
    assert_eq!(
        rx.attempts[1], first,
        "retry must reuse the original message ID"
    );
    assert_eq!(rx.refused, 0);
    assert_eq!(rig.pool.hits(), 2);
    let state = rig.state(&gateway, 1);
    let Some(RequestState::ConfirmedInbox { line, .. }) = state else {
        panic!("{state:?}");
    };
    // The gateway recorded exactly the receiver-allocated line, index included.
    let recorded: Value = serde_json::from_slice(&line).unwrap();
    assert_eq!(recorded["id"], first.as_str());
    assert_eq!(recorded["index"], 7);
    assert_eq!(rx.inner.lines[0]["id"], first.as_str());
    assert_eq!(rx.inner.lines[0]["index"], 7);
}

/// Current authorization is rechecked at the delivery boundary. Revoked before a
/// sequence number is allocated: the reply stays unallocated, other coglets on the
/// same router proceed, and after re-grant it gets a fresh higher number. Revoked
/// after allocation: the router is held (no overtaking), nothing is delivered, and
/// re-grant delivers both in order with the same message IDs and no provider resend.
#[test]
fn driver_delivery_rechecks_current_authorization_and_holds_only_allocated() {
    // Before allocation: coglet A's terminal reply is not allocated while denied.
    let rig = Rig::new("deliver-auth-pre");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let other = other_coglet();
    gateway.set_budget(&other, 100_000).unwrap();
    let mut rx = Strict::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut rx,
        )
        .unwrap();
    gateway
        .bind_step(
            &target(&other, &rig.router, 2),
            &record(&[request(2)]),
            &mut rx,
        )
        .unwrap();
    // A: admission, pre-claim and in-claim checks pass, then denied at allocation.
    rx.inner.granted_calls = None;
    let mut gate = Gate {
        inner: &mut rx,
        deny: rig.coglet.clone(),
        allow: 3,
    };
    let report = gateway.pump(1_000, &mut gate, &mut provider).unwrap();
    let id1 = request(1)["id"].as_str().unwrap().to_owned();
    let id2 = request(2)["id"].as_str().unwrap().to_owned();
    assert_eq!(report.denied, [id1.as_str()], "{report:?}");
    assert_eq!(report.confirmed, [id2.as_str()], "{report:?}");
    assert_eq!(rx.inner.lines.len(), 1);
    let later = rx.inner.lines[0]["event"]["seq"].as_u64().unwrap();
    // Re-grant: A gets a fresh number above B's and is delivered once.
    let report = gateway.pump(2_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.confirmed, [id1.as_str()], "{report:?}");
    assert_eq!(rx.refused, 0);
    assert!(rx.inner.lines[1]["event"]["seq"].as_u64().unwrap() > later);
    assert_eq!(rig.pool.hits(), 2);

    // After allocation: the first delivery attempt fails, then A is revoked.
    let rig = Rig::new("deliver-auth-post");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut rx = Strict {
        fail_next: 1,
        ..Strict::default()
    };
    for n in 1..=2 {
        gateway
            .bind_step(
                &target(&rig.coglet, &rig.router, n),
                &record(&[request(n)]),
                &mut rx,
            )
            .unwrap();
    }
    let report = gateway.pump(1_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.pending_delivery.len(), 2, "{report:?}");
    assert_eq!(rx.attempts.len(), 1);
    rx.inner.denied = true;
    let report = gateway.pump(2_000, &mut rx, &mut provider).unwrap();
    assert!(report.confirmed.is_empty(), "{report:?}");
    assert_eq!(report.denied, [id1.as_str()], "{report:?}");
    assert_eq!(rx.attempts.len(), 1, "denied: no delivery attempt");
    assert!(rx.inner.lines.is_empty());
    rx.inner.denied = false;
    let report = gateway.pump(3_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.confirmed, [id1.clone(), id2], "{report:?}");
    assert_eq!(rx.attempts[1], rx.attempts[0], "same message ID after hold");
    assert_eq!(rx.refused, 0);
    assert_eq!(rig.pool.hits(), 2);
}

/// Denies `deny` after `allow` successful checks; other coglets pass through.
struct Gate<'a> {
    inner: &'a mut Strict,
    deny: String,
    allow: usize,
}
impl Receiver for Gate<'_> {
    fn authorize(&mut self, coglet: &str) -> coglet_llm::Result<()> {
        if coglet == self.deny {
            if self.allow == 0 {
                return Err("revoked".into());
            }
            self.allow -= 1;
        }
        self.inner.authorize(coglet)
    }
    fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
        self.inner.deliver(message)
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        self.inner.inbox_line(id)
    }
}

/// The allocated number exceeds every receiver floor bound for the router, not only
/// the floor captured by the binding being allocated.
#[test]
fn driver_sequence_allocation_respects_the_highest_bound_floor() {
    let rig = Rig::new("floor-max");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut rx = Strict::default();
    rig.pool
        .modes
        .lock()
        .unwrap()
        .extend([Mode::Ambiguous, Mode::Success]);
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut rx,
        )
        .unwrap();
    let mut high = target(&rig.coglet, &rig.router, 2);
    high.seq_floor = 5_000;
    gateway
        .bind_step(&high, &record(&[request(2)]), &mut rx)
        .unwrap();
    let report = gateway.pump(1_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.confirmed.len(), 1, "{report:?}");
    reconcile_success(&mut gateway, &rig.coglet, 1);
    let report = gateway.pump(2_000, &mut rx, &mut provider).unwrap();
    assert_eq!(report.confirmed.len(), 1, "{report:?}");
    let seqs: Vec<u64> = rx
        .inner
        .lines
        .iter()
        .map(|l| l["event"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [5_001, 5_002]);
    assert_eq!(rx.refused, 0);

    // A later bind with a higher floor also lifts an earlier unallocated binding.
    let rig = Rig::new("floor-later");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut rx = Strict::default();
    rig.pool.modes.lock().unwrap().extend([Mode::Ambiguous]);
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut rx,
        )
        .unwrap();
    assert_eq!(
        gateway
            .pump(1_000, &mut rx, &mut provider)
            .unwrap()
            .uncertain
            .len(),
        1
    );
    let mut high = target(&rig.coglet, &rig.router, 2);
    high.seq_floor = 9_000;
    rig.pool.modes.lock().unwrap().extend([Mode::Ambiguous]);
    gateway
        .bind_step(&high, &record(&[request(2)]), &mut rx)
        .unwrap();
    reconcile_success(&mut gateway, &rig.coglet, 1);
    let report = gateway.pump(2_000, &mut rx, &mut provider).unwrap();
    assert_eq!(
        report.confirmed,
        [request(1)["id"].as_str().unwrap()],
        "{report:?}"
    );
    assert_eq!(rx.inner.lines[0]["event"]["seq"], 9_001);
}

/// Review F2: uncertain outcomes (provider 5xx and revoke inside the claim) stay
/// uncertain after reopening and are never resent.
#[test]
fn driver_uncertain_outcomes_are_never_resent_after_reopen() {
    let rig = Rig::new("reopen-uncertain");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut rx = Inbox::default();
    rig.pool.modes.lock().unwrap().extend([Mode::Ambiguous]);
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut rx,
        )
        .unwrap();
    assert_eq!(
        gateway
            .pump(1_000, &mut rx, &mut provider)
            .unwrap()
            .uncertain
            .len(),
        1
    );
    drop(gateway);
    drop(provider);
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    assert_eq!(
        gateway
            .pump(2_000, &mut rx, &mut provider)
            .unwrap()
            .uncertain
            .len(),
        1
    );
    assert_eq!(rig.pool.hits(), 1);

    let rig = Rig::new("reopen-revoked");
    let mut gateway = rig.gateway();
    let mut provider = rig.provider();
    let mut ok = Inbox::default();
    gateway
        .bind_step(
            &target(&rig.coglet, &rig.router, 1),
            &record(&[request(1)]),
            &mut ok,
        )
        .unwrap();
    let mut race = Inbox {
        granted_calls: Some(2),
        ..Inbox::default()
    };
    assert_eq!(
        gateway
            .pump(1_000, &mut race, &mut provider)
            .unwrap()
            .uncertain
            .len(),
        1
    );
    drop(gateway);
    let mut gateway = rig.gateway();
    assert_eq!(
        gateway
            .pump(2_000, &mut ok, &mut provider)
            .unwrap()
            .uncertain
            .len(),
        1
    );
    assert_eq!(rig.pool.hits(), 0);
}
