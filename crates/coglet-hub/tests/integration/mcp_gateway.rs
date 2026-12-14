//! Real-socket tests for the managed MCP lease gateway: a real `ComposioVendor`
//! client (loopback plaintext seam) talks to a fake Composio server, a real
//! `GatewayServer` listens on TCP, and tests drive it with raw HTTP/1.1 bytes.
//! The fake server records every request so tests can assert what the vendor saw.
#![cfg(unix)]
use coglet_hub::mcp_gateway::{
    AccountBinding, ComposioVendor, GATEWAY_PATH, Gateway, GatewayConfig, GatewayPolicy,
    GatewayServer, LEASE_PATH, NodePolicy, REVOKE_PATH, Secret, ServerConfig, ServerHandle,
    ServerPolicy,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

const VENDOR_KEY: &str = "ck_live_VENDOR_SECRET_0123456789abcdef";
const NODE_A: &str = "node-a-credential-7f3a91";
const NODE_B: &str = "node-b-credential-c2d410";
const GW_URL: &str = "https://hub.example.test/mcp/v1/gateway";

// ---------------------------------------------------------------- fake vendor
#[derive(Clone, Debug)]
struct Rec {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}
impl Rec {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}
#[derive(Default)]
struct FakeState {
    log: Mutex<Vec<Rec>>,
    fail_calls: AtomicBool,
    echo_key: AtomicBool,
    foreign_origin: AtomicBool,
    slow_ms: AtomicU64,
    next: AtomicU64,
}
struct Fake {
    addr: SocketAddr,
    state: Arc<FakeState>,
}
impl Fake {
    fn log(&self) -> Vec<Rec> {
        self.state.log.lock().unwrap().clone()
    }
    fn mcp_posts(&self, method: &str) -> usize {
        self.log()
            .iter()
            .filter(|r| {
                r.path.starts_with("/tool_router/v3/")
                    && r.body.contains(&format!("\"method\":\"{method}\""))
            })
            .count()
    }
    fn sessions_created(&self) -> Vec<Rec> {
        self.log()
            .into_iter()
            .filter(|r| r.method == "POST" && r.path == "/api/v3.1/tool_router/session")
            .collect()
    }
    fn sessions_deleted(&self) -> Vec<String> {
        self.log()
            .into_iter()
            .filter(|r| r.method == "DELETE")
            .map(|r| r.path)
            .collect()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Rec> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[end + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Rec {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}
fn write_response(stream: &mut TcpStream, status: u16, headers: &[(&str, String)], body: &str) {
    let mut head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn spawn_fake() -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(FakeState::default());
    let st = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let st = st.clone();
            std::thread::spawn(move || {
                let Some(rec) = read_request(&mut stream) else {
                    return;
                };
                st.log.lock().unwrap().push(rec.clone());
                if rec.header("x-api-key") != Some(VENDOR_KEY) {
                    return write_response(&mut stream, 401, &[], "{\"error\":\"bad key\"}");
                }
                if rec.method == "POST" && rec.path == "/api/v3.1/tool_router/session" {
                    let n = st.next.fetch_add(1, Ordering::SeqCst);
                    let origin = if st.foreign_origin.load(Ordering::SeqCst) {
                        "http://127.0.0.1:1".to_owned()
                    } else {
                        format!("http://{}", stream.local_addr().unwrap())
                    };
                    let body = json!({"session_id": format!("trs_{n}"), "mcp": {"type":"http","url": format!("{origin}/tool_router/v3/trs_{n}/mcp")},
                        "tool_router_tools": [], "config": {}, "user_id": "x"});
                    return write_response(&mut stream, 201, &[], &body.to_string());
                }
                if rec.method == "DELETE" && rec.path.starts_with("/api/v3.1/tool_router/session/")
                {
                    return write_response(&mut stream, 200, &[], "{\"deleted\":true}");
                }
                if rec.method == "POST" && rec.path.starts_with("/tool_router/v3/") {
                    let msg: Value = serde_json::from_str(&rec.body).unwrap_or(Value::Null);
                    let id = msg["id"].clone();
                    match msg["method"].as_str().unwrap_or("") {
                        "initialize" => {
                            let b = json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}});
                            write_response(
                                &mut stream,
                                200,
                                &[
                                    ("Content-Type", "application/json".into()),
                                    ("Mcp-Session-Id", "up-sess-1".into()),
                                ],
                                &b.to_string(),
                            )
                        }
                        m if m.starts_with("notifications/") => {
                            write_response(&mut stream, 202, &[], "")
                        }
                        "tools/list" => {
                            let server_req = json!({"jsonrpc":"2.0","id":99,"method":"sampling/createMessage","params":{}});
                            let b = json!({"jsonrpc":"2.0","id":id,"result":{"tools":[
                                {"name":"GMAIL_FETCH_EMAILS","inputSchema":{}},
                                {"name":"GMAIL_SEND_EMAIL","inputSchema":{}}]}});
                            let sse = format!(
                                ": keepalive\n\nid: 1\ndata: {server_req}\n\ndata: {b}\n\n"
                            );
                            write_response(
                                &mut stream,
                                200,
                                &[("Content-Type", "text/event-stream".into())],
                                &sse,
                            )
                        }
                        "tools/call" => {
                            let ms = st.slow_ms.load(Ordering::SeqCst);
                            if ms > 0 {
                                std::thread::sleep(Duration::from_millis(ms));
                            }
                            if st.fail_calls.load(Ordering::SeqCst) {
                                return write_response(
                                    &mut stream,
                                    500,
                                    &[],
                                    "{\"error\":\"boom\"}",
                                );
                            }
                            let text = if st.echo_key.load(Ordering::SeqCst) {
                                VENDOR_KEY.to_owned()
                            } else {
                                "ok".to_owned()
                            };
                            let b = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":text}],"isError":false}});
                            write_response(
                                &mut stream,
                                200,
                                &[("Content-Type", "application/json".into())],
                                &b.to_string(),
                            )
                        }
                        _ => write_response(
                            &mut stream,
                            200,
                            &[("Content-Type", "application/json".into())],
                            &json!({"jsonrpc":"2.0","id":id,"result":{}}).to_string(),
                        ),
                    }
                    return;
                }
                write_response(&mut stream, 404, &[], "{}");
            });
        }
    });
    Fake { addr, state }
}

// ------------------------------------------------------------------- fixture
struct Fx {
    fake: Fake,
    gw: Arc<Gateway>,
    server: Option<ServerHandle>,
    clock: Arc<AtomicU64>,
    addr: SocketAddr,
}
fn policy(tools: &[&str]) -> GatewayPolicy {
    let mut p = GatewayPolicy::default();
    p.nodes
        .insert("node-a".into(), NodePolicy::from_credential(NODE_A));
    p.nodes
        .insert("node-b".into(), NodePolicy::from_credential(NODE_B));
    p.servers.insert(
        "gmail".into(),
        ServerPolicy {
            required_arguments: Default::default(),
            toolkit: "gmail".into(),
            vendor_user_id: "hub-user-1".into(),
            reviewed_tools: tools.iter().map(|s| s.to_string()).collect(),
            accounts: vec![
                AccountBinding {
                    id: "work".into(),
                    label: "Work".into(),
                    connected_account_id: "ca_work_AAA111".into(),
                },
                AccountBinding {
                    id: "personal".into(),
                    label: "Personal".into(),
                    connected_account_id: "ca_pers_BBB222".into(),
                },
            ],
            nodes: BTreeSet::from(["node-a".to_string()]),
        },
    );
    p.servers.insert(
        "linear".into(),
        ServerPolicy {
            required_arguments: Default::default(),
            toolkit: "linear".into(),
            vendor_user_id: "hub-user-1".into(),
            reviewed_tools: BTreeSet::from(["LINEAR_LIST_ISSUES".to_string()]),
            accounts: vec![],
            nodes: BTreeSet::from(["node-b".to_string()]),
        },
    );
    p
}
#[test]
fn required_arguments_refuse_before_vendor_dispatch_and_survive_policy_restore() {
    let fx = fixture(|_| {});
    let mut p = policy(&["GMAIL_FETCH_EMAILS"]);
    p.servers
        .get_mut("gmail")
        .unwrap()
        .required_arguments
        .insert(
            "GMAIL_FETCH_EMAILS".into(),
            [("calendar_id".into(), json!("acceptance-only"))].into(),
        );
    fx.gw.update_policy(p.clone());
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    for args in [
        Value::Null,
        json!({}),
        json!({"calendar_id":"primary"}),
        json!({"calendar_id":["acceptance-only"]}),
    ] {
        let r = mcp(
            &fx,
            &token,
            Some(&sid),
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"GMAIL_FETCH_EMAILS","arguments":args}}),
        );
        assert_eq!(r.status, if args.is_null() { 400 } else { 403 }, "{r:?}");
    }
    assert_eq!(fx.fake.mcp_posts("tools/call"), 0);
    let body = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"GMAIL_FETCH_EMAILS","arguments":{"calendar_id":"acceptance-only","extra":true}}});
    assert_eq!(mcp(&fx, &token, Some(&sid), &body).status, 200);
    assert_eq!(fx.fake.mcp_posts("tools/call"), 1);
    fx.gw.update_policy(policy(&["GMAIL_FETCH_EMAILS"]));
    fx.gw.update_policy(p);
    assert_ne!(mcp(&fx, &token, Some(&sid), &body).status, 200);
    assert_eq!(fx.fake.mcp_posts("tools/call"), 1);
}

fn fixture(tweak: impl FnOnce(&mut GatewayConfig)) -> Fx {
    let fake = spawn_fake();
    let vendor = ComposioVendor::loopback_plaintext_for_tests(
        &format!("http://{}", fake.addr),
        Secret::new(VENDOR_KEY),
        262_144,
    )
    .unwrap();
    let clock = Arc::new(AtomicU64::new(1_800_000_000));
    let c2 = clock.clone();
    let mut cfg = GatewayConfig::new(GW_URL);
    cfg.upstream_timeout = Duration::from_secs(5);
    tweak(&mut cfg);
    let gw = Arc::new(
        Gateway::new(
            policy(&["GMAIL_FETCH_EMAILS", "GMAIL_CREATE_EMAIL_DRAFT"]),
            Arc::new(vendor),
            cfg,
            Some(Arc::new(move || c2.load(Ordering::SeqCst))),
        )
        .unwrap(),
    );
    let server = GatewayServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        gw.clone(),
        ServerConfig::default(),
    )
    .unwrap();
    let addr = server.local_addr();
    Fx {
        fake,
        gw,
        server: Some(server),
        clock,
        addr,
    }
}
impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(s) = self.server.take() {
            s.shutdown();
        }
    }
}

#[derive(Debug)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}
impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
    fn header(&self, n: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v.as_str())
    }
}
fn raw(addr: SocketAddr, bytes: &[u8]) -> Resp {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let _ = s.write_all(bytes);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.to_owned(), v.trim().to_owned()))
        })
        .collect();
    Resp {
        status,
        headers,
        body: body.to_owned(),
    }
}
fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Resp {
    let mut b = format!("{method} {path} HTTP/1.1\r\nHost: hub.example.test\r\n").into_bytes();
    for (k, v) in headers {
        b.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-length"))
    {
        b.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    }
    b.extend_from_slice(b"Connection: close\r\n\r\n");
    b.extend_from_slice(body);
    raw(addr, &b)
}
fn lease(fx: &Fx, cred: &str, server: &str, account: Option<&str>) -> Resp {
    let mut body = json!({"adapter":"SoftmaxMCPHost","server":server});
    if let Some(a) = account {
        body["account"] = json!(a);
    }
    request(
        fx.addr,
        "POST",
        LEASE_PATH,
        &[
            ("Authorization", &format!("Bearer {cred}")),
            ("Content-Type", "application/json"),
        ],
        body.to_string().as_bytes(),
    )
}
fn token_of(r: &Resp) -> String {
    r.json()["secrets"][0]
        .as_str()
        .unwrap_or_else(|| panic!("no token in {r:?}"))
        .to_owned()
}
fn mcp(fx: &Fx, token: &str, sid: Option<&str>, body: &Value) -> Resp {
    let auth = format!("Bearer {token}");
    let mut h = vec![
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
        ("MCP-Protocol-Version", "2025-06-18"),
    ];
    if let Some(s) = sid {
        h.push(("Mcp-Session-Id", s));
    }
    request(
        fx.addr,
        "POST",
        GATEWAY_PATH,
        &h,
        body.to_string().as_bytes(),
    )
}
fn init(fx: &Fx, token: &str) -> String {
    let r = mcp(
        fx,
        token,
        None,
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
    );
    assert_eq!(r.status, 200, "{r:?}");
    let sid = r.header("mcp-session-id").expect("session id").to_owned();
    let n = mcp(
        fx,
        token,
        Some(&sid),
        &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
    assert_eq!(n.status, 202, "{n:?}");
    sid
}
fn call(name: &str) -> Value {
    json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":{"q":"x"}}})
}

// --------------------------------------------------------------------- tests
#[test]
fn lease_response_matches_contract_and_never_carries_vendor_secrets() {
    let fx = fixture(|_| {});
    let r = lease(&fx, NODE_A, "gmail", Some("work"));
    assert_eq!(r.status, 200, "{r:?}");
    let v = r.json();
    let token = token_of(&r);
    assert!(
        token.starts_with("sml1_")
            && token.len() == 5 + 64
            && token[5..].bytes().all(|b| b.is_ascii_hexdigit())
    );
    assert_eq!(v["endpoint"], GW_URL);
    assert_eq!(v["headers"]["Authorization"], format!("Bearer {token}"));
    assert_eq!(v["expiresUnixSeconds"], 1_800_000_000u64 + 900);
    assert_eq!(v["selectedAccount"], "work");
    assert_eq!(
        v["accounts"],
        json!([{"id":"work","label":"Work"},{"id":"personal","label":"Personal"}])
    );
    assert_eq!(v["secrets"], json!([token]));
    // Nothing vendor-side crosses to the node.
    for needle in [
        VENDOR_KEY,
        "ca_work_AAA111",
        "ca_pers_BBB222",
        "trs_0",
        "hub-user-1",
        "/tool_router/v3/trs_",
    ] {
        assert!(!r.body.contains(needle), "lease response leaked {needle}");
    }
    // The hub minted a vendor session with exactly the documented direct-tools fields.
    let created = fx.fake.sessions_created();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].header("x-api-key"), Some(VENDOR_KEY));
    let body: Value = serde_json::from_str(&created[0].body).unwrap();
    assert_eq!(
        body,
        json!({"user_id":"hub-user-1","toolkits":{"enable":["gmail"]},
            "tools":{"gmail":{"enable":["GMAIL_CREATE_EMAIL_DRAFT","GMAIL_FETCH_EMAILS"]}},
            "connected_accounts":{"gmail":["ca_work_AAA111"]},
            "manage_connections":{"enable":false},"workbench":{"enable":false},
            "preload":{"tools":"all"},"search":{"enable":false},"execute":{"enable_multi_execute":false}})
    );
    // Tokens are random per lease.
    assert_ne!(token, token_of(&lease(&fx, NODE_A, "gmail", Some("work"))));
}

#[test]
fn real_gateway_path_forwards_with_vendor_key_and_filters_unreviewed_tools() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    assert_eq!(sid, "up-sess-1");

    let list = mcp(
        &fx,
        &token,
        Some(&sid),
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    assert_eq!(list.status, 200, "{list:?}");
    assert_eq!(list.header("content-type"), Some("application/json"));
    let tools = list.json()["result"]["tools"].clone();
    assert_eq!(
        tools.as_array().unwrap().len(),
        1,
        "unreviewed tool and server->client request must be dropped: {list:?}"
    );
    assert_eq!(tools[0]["name"], "GMAIL_FETCH_EMAILS");
    assert!(!list.body.contains("sampling"));

    let c = mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS"));
    assert_eq!(c.status, 200, "{c:?}");
    assert_eq!(c.json()["result"]["content"][0]["text"], "ok");

    // What the vendor saw: the key (hub-held), the session pinned to this lease, and never the node token.
    let mcp_reqs: Vec<Rec> = fx
        .fake
        .log()
        .into_iter()
        .filter(|r| r.path.starts_with("/tool_router/v3/"))
        .collect();
    assert_eq!(mcp_reqs.len(), 4);
    for r in &mcp_reqs {
        assert_eq!(r.path, "/tool_router/v3/trs_0/mcp");
        assert_eq!(r.header("x-api-key"), Some(VENDOR_KEY));
        assert!(
            r.header("authorization").is_none(),
            "node bearer must not be forwarded"
        );
        assert!(!r.body.contains(&token) && !r.headers.iter().any(|(_, v)| v.contains(&token)));
    }
    assert_eq!(mcp_reqs[1].header("mcp-session-id"), Some("up-sess-1"));
    // None of the node-visible responses ever contain the vendor key.
    for r in [&list, &c] {
        assert!(
            !r.body.contains(VENDOR_KEY) && r.headers.iter().all(|(_, v)| !v.contains(VENDOR_KEY))
        );
    }
}

#[test]
fn leases_expire_and_vendor_session_is_deleted() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    fx.clock.fetch_add(899, Ordering::SeqCst);
    assert_eq!(
        mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS")).status,
        200
    );
    fx.clock.fetch_add(1, Ordering::SeqCst); // now == expiry
    let calls_before = fx.fake.mcp_posts("tools/call");
    let late = mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS"));
    assert_eq!(late.status, 401, "{late:?}");
    assert_eq!(late.header("www-authenticate"), Some("Bearer"));
    assert_eq!(
        fx.fake.mcp_posts("tools/call"),
        calls_before,
        "expired lease must not reach the vendor"
    );
    fx.gw.sweep();
    assert_eq!(
        fx.fake.sessions_deleted(),
        vec!["/api/v3.1/tool_router/session/trs_0".to_string()]
    );
    assert_eq!(fx.fake.mcp_posts("tools/call"), calls_before);
    assert_eq!(fx.gw.active_lease_count(), 0);
}

#[test]
fn lease_ttl_config_cannot_exceed_900_seconds_or_use_plain_http_endpoint() {
    let vendor = || {
        Arc::new(
            ComposioVendor::loopback_plaintext_for_tests(
                "http://127.0.0.1:9",
                Secret::new(VENDOR_KEY),
                1024,
            )
            .unwrap(),
        )
    };
    let mut cfg = GatewayConfig::new(GW_URL);
    cfg.lease_ttl_secs = 901;
    assert!(Gateway::new(policy(&[]), vendor(), cfg, None).is_err());
    let mut cfg = GatewayConfig::new(GW_URL);
    cfg.lease_ttl_secs = 0;
    assert!(Gateway::new(policy(&[]), vendor(), cfg, None).is_err());
    assert!(
        Gateway::new(
            policy(&[]),
            vendor(),
            GatewayConfig::new("http://hub.example.test/mcp/v1/gateway"),
            None
        )
        .is_err()
    );
    // The vendor client itself refuses to send the key over non-loopback plaintext or non-https.
    assert!(
        ComposioVendor::new("http://backend.composio.dev", Secret::new(VENDOR_KEY), 1024).is_err()
    );
    assert!(
        ComposioVendor::loopback_plaintext_for_tests(
            "http://10.0.0.5:80",
            Secret::new(VENDOR_KEY),
            1024
        )
        .is_err()
    );
    assert!(
        ComposioVendor::new(
            "https://backend.composio.dev",
            Secret::new(VENDOR_KEY),
            1024
        )
        .is_ok()
    );
}

#[test]
fn revocation_by_lease_node_self_and_policy_change() {
    let fx = fixture(|_| {});
    // operator revokes one lease
    let r1 = lease(&fx, NODE_A, "gmail", Some("work"));
    let t1 = token_of(&r1);
    let sid = init(&fx, &t1);
    let id = fx
        .gw
        .audit_snapshot()
        .iter()
        .find(|a| a.kind == "lease.issue")
        .unwrap()
        .lease_id
        .clone()
        .unwrap();
    assert_eq!(fx.gw.revoke_lease(&id), 1);
    assert_eq!(
        mcp(&fx, &t1, Some(&sid), &call("GMAIL_FETCH_EMAILS")).status,
        401
    );
    assert_eq!(fx.fake.mcp_posts("tools/call"), 0);
    assert_eq!(fx.fake.sessions_deleted().len(), 1);

    // whole node revoked (e.g. credential rotated)
    let t2 = token_of(&lease(&fx, NODE_A, "gmail", Some("personal")));
    let t3 = token_of(&lease(&fx, NODE_A, "gmail", None));
    assert_eq!(fx.gw.revoke_node("node-a"), 2);
    assert_eq!(
        mcp(
            &fx,
            &t2,
            None,
            &json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        )
        .status,
        401
    );
    assert_eq!(
        mcp(
            &fx,
            &t3,
            None,
            &json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        )
        .status,
        401
    );

    // node self-revokes with the lease token
    let t4 = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let rv = request(
        fx.addr,
        "POST",
        REVOKE_PATH,
        &[
            ("Authorization", &format!("Bearer {t4}")),
            ("Content-Type", "application/json"),
        ],
        b"{}",
    );
    assert_eq!(rv.status, 204, "{rv:?}");
    assert_eq!(
        mcp(
            &fx,
            &t4,
            None,
            &json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        )
        .status,
        401
    );
    // revoke endpoint does not accept the node credential or garbage
    let bad = request(
        fx.addr,
        "POST",
        REVOKE_PATH,
        &[
            ("Authorization", &format!("Bearer {NODE_A}")),
            ("Content-Type", "application/json"),
        ],
        b"{}",
    );
    assert_eq!(bad.status, 401);

    // Policy replacement conservatively revokes all outstanding leases.
    let t5 = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let t6 = token_of(&lease(&fx, NODE_B, "linear", None));
    let revoked = fx.gw.update_policy(policy(&["GMAIL_FETCH_EMAILS"]));
    assert_eq!(revoked, 2);
    assert_eq!(
        mcp(
            &fx,
            &t5,
            None,
            &json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        )
        .status,
        401
    );
    assert_eq!(
        mcp(
            &fx,
            &t6,
            None,
            &json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        )
        .status,
        401
    );
}

#[test]
fn revocation_applies_to_calls_already_in_flight() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    fx.fake.state.slow_ms.store(600, Ordering::SeqCst);
    let id = fx
        .gw
        .audit_snapshot()
        .iter()
        .find(|a| a.kind == "lease.issue")
        .unwrap()
        .lease_id
        .clone()
        .unwrap();
    let gw = fx.gw.clone();
    let h = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        gw.revoke_lease(&id)
    });
    let r = mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS"));
    assert_eq!(h.join().unwrap(), 1);
    assert_eq!(
        r.status, 401,
        "result of a revoked lease must not be delivered: {r:?}"
    );
    assert!(!r.body.contains("ok"));
}

#[test]
fn account_node_server_and_tool_restrictions() {
    let fx = fixture(|_| {});
    // node authentication / authorization
    assert_eq!(lease(&fx, "wrong-credential", "gmail", None).status, 401);
    assert_eq!(
        lease(&fx, NODE_B, "gmail", Some("work")).status,
        403,
        "node-b is not allowed gmail"
    );
    assert_eq!(lease(&fx, NODE_A, "linear", None).status, 403);
    assert_eq!(lease(&fx, NODE_A, "nope", None).status, 400);
    assert_eq!(
        lease(&fx, NODE_A, "gmail", Some("someone-else")).status,
        400,
        "unknown account is not guessed"
    );
    let wrong_adapter = request(
        fx.addr,
        "POST",
        LEASE_PATH,
        &[
            ("Authorization", &format!("Bearer {NODE_A}")),
            ("Content-Type", "application/json"),
        ],
        br#"{"adapter":"Other","server":"gmail"}"#,
    );
    assert_eq!(wrong_adapter.status, 400);
    // local_stdio leases are not served by this endpoint; unknown fields are rejected
    let local = request(
        fx.addr,
        "POST",
        LEASE_PATH,
        &[
            ("Authorization", &format!("Bearer {NODE_A}")),
            ("Content-Type", "application/json"),
        ],
        br#"{"adapter":"SoftmaxMCPHost","server":"gmail","kind":"local_stdio"}"#,
    );
    assert_eq!(local.status, 400);
    let created_before = fx.fake.sessions_created().len();
    assert_eq!(
        created_before, 0,
        "rejected requests never mint vendor sessions"
    );

    let work = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &work);
    let post = |b: Value| mcp(&fx, &work, Some(&sid), &b);
    // unreviewed tool (present at the vendor) is denied before leaving the hub
    assert_eq!(post(call("GMAIL_SEND_EMAIL")).status, 403);
    assert_eq!(
        post(call("gmail_fetch_emails")).status,
        403,
        "tool names are exact"
    );
    assert_eq!(
        post(json!({"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"x"}})).status,
        403
    );
    assert_eq!(
        post(json!({"jsonrpc":"2.0","id":1,"method":"sampling/createMessage","params":{}})).status,
        403
    );
    // account/session smuggling and batches
    let mut smuggle = call("GMAIL_FETCH_EMAILS");
    smuggle["params"]["_meta"] = json!({"account":"personal"});
    assert_eq!(post(smuggle).status, 400);
    let mut smuggle2 = call("GMAIL_FETCH_EMAILS");
    smuggle2["params"]["connected_account_id"] = json!("ca_pers_BBB222");
    assert_eq!(post(smuggle2).status, 400);
    let mut top = call("GMAIL_FETCH_EMAILS");
    top["account"] = json!("personal");
    assert_eq!(post(top).status, 400);
    assert_eq!(
        post(json!([
            call("GMAIL_FETCH_EMAILS"),
            call("GMAIL_FETCH_EMAILS")
        ]))
        .status,
        400
    );
    assert_eq!(
        post(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GMAIL_FETCH_EMAILS","arguments":"str"}})).status,
        400
    );
    assert_eq!(
        post(json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"GMAIL_FETCH_EMAILS"}}))
            .status,
        400,
        "id-less tools/call is a notification"
    );
    // progressToken is the only allowed _meta field
    let mut ok = call("GMAIL_FETCH_EMAILS");
    ok["params"]["_meta"] = json!({"progressToken":"p1"});
    assert_eq!(post(ok).status, 200);
    assert_eq!(
        fx.fake.mcp_posts("tools/call"),
        1,
        "only the one valid call reached the vendor"
    );

    // discovery lease (no account) can list but never call, even a reviewed tool
    let disc = token_of(&lease(&fx, NODE_A, "gmail", None));
    assert!(
        fx.gw
            .audit_snapshot()
            .iter()
            .any(|a| a.kind == "lease.issue" && a.account.is_none())
    );
    let created = fx.fake.sessions_created();
    let body: Value = serde_json::from_str(&created.last().unwrap().body).unwrap();
    assert!(body.get("connected_accounts").is_none());
    let dsid = init(&fx, &disc);
    assert_eq!(
        mcp(
            &fx,
            &disc,
            Some(&dsid),
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})
        )
        .status,
        200
    );
    assert_eq!(
        mcp(&fx, &disc, Some(&dsid), &call("GMAIL_FETCH_EMAILS")).status,
        403
    );
    assert_eq!(fx.fake.mcp_posts("tools/call"), 1);

    // a lease for account "work" is pinned in the vendor session; it can't name another
    let sessions = fx.fake.sessions_created();
    let b0: Value = serde_json::from_str(&sessions[0].body).unwrap();
    assert_eq!(
        b0["connected_accounts"],
        json!({"gmail":["ca_work_AAA111"]})
    );
}

#[test]
fn http_method_header_body_and_endpoint_bounds() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    let upstream_before = fx.fake.log().len();
    let auth = format!("Bearer {token}");
    let good: &[(&str, &str)] = &[
        ("Authorization", &auth),
        ("Content-Type", "application/json"),
    ];
    let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let with = |extra: &[(&str, &str)]| {
        let mut h = good.to_vec();
        h.extend_from_slice(extra);
        request(fx.addr, "POST", GATEWAY_PATH, &h, body)
    };

    for m in ["GET", "DELETE", "PUT", "PATCH", "OPTIONS", "HEAD"] {
        let r = request(fx.addr, m, GATEWAY_PATH, good, b"");
        assert_eq!(r.status, 405, "{m}: {r:?}");
        assert_eq!(r.header("allow"), Some("POST"));
    }
    // unknown headers: vendor credentials and forwarding headers can't be injected
    for (name, v) in [
        ("x-api-key", VENDOR_KEY),
        ("x-user-api-key", "u"),
        ("x-org-id", "o"),
        ("x-project-id", "p"),
        ("x-forwarded-for", "1.2.3.4"),
        ("Cookie", "a=b"),
    ] {
        assert_eq!(with(&[(name, v)]).status, 400, "{name}");
    }
    assert_eq!(
        with(&[("Authorization", &auth)]).status,
        400,
        "duplicate Authorization"
    );
    assert_eq!(
        with(&[("Mcp-Session-Id", &sid), ("Mcp-Session-Id", &sid)]).status,
        400
    );
    assert_eq!(with(&[("Transfer-Encoding", "chunked")]).status, 400);
    assert_eq!(with(&[("Expect", "100-continue")]).status, 400);
    assert_eq!(with(&[("Upgrade", "websocket")]).status, 400);
    assert_eq!(with(&[("MCP-Protocol-Version", "1999-01-01")]).status, 400);
    let dup_len = format!(
        "POST {GATEWAY_PATH} HTTP/1.1\r\nHost: h\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {n}\r\nContent-Length: {n}\r\n\r\n{b}",
        n = body.len(),
        b = std::str::from_utf8(body).unwrap()
    );
    assert_eq!(
        raw(fx.addr, dup_len.as_bytes()).status,
        400,
        "duplicate content-length"
    );
    // content type, auth, missing length, bad request line, query strings, other paths
    assert_eq!(
        request(
            fx.addr,
            "POST",
            GATEWAY_PATH,
            &[("Authorization", &auth), ("Content-Type", "text/plain")],
            body
        )
        .status,
        415
    );
    assert_eq!(
        request(
            fx.addr,
            "POST",
            GATEWAY_PATH,
            &[("Content-Type", "application/json")],
            body
        )
        .status,
        401
    );
    assert_eq!(
        request(
            fx.addr,
            "POST",
            GATEWAY_PATH,
            &[
                ("Authorization", "Bearer sml1_unknown"),
                ("Content-Type", "application/json")
            ],
            body
        )
        .status,
        401
    );
    assert_eq!(
        request(
            fx.addr,
            "POST",
            GATEWAY_PATH,
            &[
                ("Authorization", &format!("Basic {token}")),
                ("Content-Type", "application/json")
            ],
            body
        )
        .status,
        401
    );
    assert_eq!(
        request(fx.addr, "POST", &format!("{GATEWAY_PATH}?x=1"), good, body).status,
        400
    );
    assert_eq!(
        request(fx.addr, "POST", "/mcp/v1/gateway/", good, body).status,
        404
    );
    assert_eq!(
        request(fx.addr, "POST", "/api/v3.1/tool_router/session", good, body).status,
        404
    );
    assert_eq!(
        raw(fx.addr, b"POST /mcp/v1/gateway HTTP/1.0\r\n\r\n").status,
        400
    );
    let nolen = format!(
        "POST {GATEWAY_PATH} HTTP/1.1\r\nHost: h\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\n\r\n"
    );
    assert_eq!(raw(fx.addr, nolen.as_bytes()).status, 400);
    let chunked_smuggle = format!(
        "POST {GATEWAY_PATH} HTTP/1.1\r\nHost: h\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}GET /x HTTP/1.1\r\n\r\n",
        body.len(),
        std::str::from_utf8(body).unwrap()
    );
    assert_eq!(
        raw(fx.addr, chunked_smuggle.as_bytes()).status,
        400,
        "bytes beyond Content-Length are rejected"
    );
    // body bounds
    let huge = vec![b'a'; 98_305];
    assert_eq!(
        request(fx.addr, "POST", GATEWAY_PATH, good, &huge).status,
        413
    );
    let big_json = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GMAIL_FETCH_EMAILS","arguments":{"q":"a".repeat(98_000)}}});
    assert_eq!(
        mcp(&fx, &token, Some(&sid), &big_json).status,
        200,
        "within the 98304-byte bound is allowed"
    );
    let before = fx.fake.log().len();
    assert_eq!(
        request(fx.addr, "POST", GATEWAY_PATH, good, b"{not json").status,
        400
    );
    assert_eq!(
        request(
            fx.addr,
            "POST",
            LEASE_PATH,
            &[
                ("Authorization", &format!("Bearer {NODE_A}")),
                ("Content-Type", "application/json")
            ],
            &vec![b' '; 5000]
        )
        .status,
        413
    );
    assert_eq!(
        fx.fake.log().len(),
        before,
        "no rejected request reached the vendor"
    );
    // none of the rejected requests above reached the vendor
    let after_rejects = fx.fake.log().len();
    assert!(after_rejects >= upstream_before);
    assert_eq!(fx.fake.mcp_posts("ping"), 0);
}

#[test]
fn mcp_session_id_is_bound_to_the_lease() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    let before = fx.fake.log().len();
    assert_eq!(
        mcp(
            &fx,
            &token,
            Some("attacker-chosen"),
            &call("GMAIL_FETCH_EMAILS")
        )
        .status,
        404
    );
    assert_eq!(
        mcp(&fx, &token, None, &call("GMAIL_FETCH_EMAILS")).status,
        404
    );
    assert_eq!(fx.fake.log().len(), before);
    assert_eq!(
        mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS")).status,
        200
    );
}

#[test]
fn writes_are_never_retried_and_upstream_errors_do_not_leak() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    fx.fake.state.fail_calls.store(true, Ordering::SeqCst);
    let r = mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS"));
    assert_eq!(r.status, 502);
    assert!(
        !r.body.contains("boom"),
        "vendor error bodies are not relayed"
    );
    assert_eq!(
        fx.fake.mcp_posts("tools/call"),
        1,
        "exactly one upstream attempt"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        fx.fake.mcp_posts("tools/call"),
        1,
        "no delayed retry either"
    );
    // Timeout: also a single attempt, reported as upstream failure.
    let fx2 = fixture(|c| c.upstream_timeout = Duration::from_millis(200));
    let t2 = token_of(&lease(&fx2, NODE_A, "gmail", Some("work")));
    let s2 = init(&fx2, &t2);
    fx2.fake.state.slow_ms.store(700, Ordering::SeqCst);
    let slow = mcp(&fx2, &t2, Some(&s2), &call("GMAIL_FETCH_EMAILS"));
    assert_eq!(slow.status, 502, "{slow:?}");
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(fx2.fake.mcp_posts("tools/call"), 1);
}

#[test]
fn vendor_key_echoed_by_upstream_is_dropped_and_foreign_origins_are_refused() {
    let fx = fixture(|_| {});
    let token = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &token);
    fx.fake.state.echo_key.store(true, Ordering::SeqCst);
    let r = mcp(&fx, &token, Some(&sid), &call("GMAIL_FETCH_EMAILS"));
    assert_eq!(r.status, 502);
    assert!(!r.body.contains(VENDOR_KEY) && r.headers.iter().all(|(_, v)| !v.contains(VENDOR_KEY)));

    // A vendor response pointing the MCP URL at another origin would receive the key: refused.
    fx.fake.state.foreign_origin.store(true, Ordering::SeqCst);
    let l = lease(&fx, NODE_A, "gmail", Some("work"));
    assert_eq!(l.status, 502, "{l:?}");
    assert!(!l.body.contains("127.0.0.1:1"));
    assert_eq!(
        fx.gw.active_lease_count(),
        1,
        "no lease recorded for the refused session"
    );
}

#[test]
fn quotas_bound_requests_leases_and_concurrency() {
    let fx = fixture(|c| {
        c.max_requests_per_lease = 3;
        c.max_leases_per_node = 2;
        c.max_in_flight_per_lease = 1;
    });
    let a = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let _b = token_of(&lease(&fx, NODE_A, "gmail", Some("personal")));
    assert_eq!(lease(&fx, NODE_A, "gmail", Some("work")).status, 429);
    assert_eq!(
        fx.fake.sessions_created().len(),
        2,
        "no vendor session minted past the cap"
    );
    let sid = init(&fx, &a); // 2 requests
    assert_eq!(
        mcp(
            &fx,
            &a,
            Some(&sid),
            &json!({"jsonrpc":"2.0","id":2,"method":"ping"})
        )
        .status,
        200
    ); // 3rd
    assert_eq!(
        mcp(
            &fx,
            &a,
            Some(&sid),
            &json!({"jsonrpc":"2.0","id":3,"method":"ping"})
        )
        .status,
        429
    );

    let fx = fixture(|c| c.max_in_flight_per_lease = 1);
    let t = token_of(&lease(&fx, NODE_A, "gmail", Some("work")));
    let sid = init(&fx, &t);
    fx.fake.state.slow_ms.store(500, Ordering::SeqCst);
    let addr = fx.addr;
    let (t2, s2) = (t.clone(), sid.clone());
    let h = std::thread::spawn(move || {
        let auth = format!("Bearer {t2}");
        request(
            addr,
            "POST",
            GATEWAY_PATH,
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
                ("Mcp-Session-Id", &s2),
            ],
            call("GMAIL_FETCH_EMAILS").to_string().as_bytes(),
        )
    });
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        mcp(
            &fx,
            &t,
            Some(&sid),
            &json!({"jsonrpc":"2.0","id":9,"method":"ping"})
        )
        .status,
        429
    );
    assert_eq!(h.join().unwrap().status, 200);
}

#[test]
fn secrets_never_appear_in_debug_audit_or_errors() {
    let fx = fixture(|_| {});
    let l = lease(&fx, NODE_A, "gmail", Some("work"));
    let token = token_of(&l);
    let sid = init(&fx, &token);
    let _ = mcp(&fx, &token, Some(&sid), &call("GMAIL_SEND_EMAIL"));
    let _ = lease(&fx, "wrong", "gmail", None);
    let audit = serde_json::to_string(&fx.gw.audit_snapshot()).unwrap();
    for secret in [VENDOR_KEY, token.as_str(), NODE_A, "ca_work_AAA111"] {
        assert!(!audit.contains(secret), "audit leaked a secret");
    }
    assert!(audit.contains("gateway.deny") && audit.contains("lease.issue"));
    let vendor = ComposioVendor::loopback_plaintext_for_tests(
        "http://127.0.0.1:9",
        Secret::new(VENDOR_KEY),
        1024,
    )
    .unwrap();
    assert!(!format!("{vendor:?} {:?}", Secret::new(VENDOR_KEY)).contains(VENDOR_KEY));
    assert!(
        !format!("{:?}", policy(&[]).nodes).contains(NODE_A),
        "node credentials are stored hashed only"
    );
}
