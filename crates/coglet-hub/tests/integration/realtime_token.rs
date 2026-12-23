#![cfg(unix)]
//! ADR-0050 `hub.realtime_token` through the real serving kernel: authorization
//! precedes any secret/provider access, secrets never reach replies or storage,
//! and the framed method works over a real encrypted iroh session.
use coglet_hub::{Kernel, realtime::RealtimeSettings};
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
};
use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const KEY: &str = "sk-host-secret-canary-7f3a";
const METHOD: &str = "hub.realtime_token";

#[path = "../support/realtime_broker.rs"]
mod broker_regressions;
#[path = "../support/realtime_publication.rs"]
mod publication_regressions;
#[path = "../support/realtime_secret_access.rs"]
mod secret_access_regressions;

struct Provider {
    endpoint: String,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
}
/// Loopback provider. `status`/`reply` answer every request; `hold` (if any)
/// receives a signal when a request arrives and blocks until released.
fn provider(
    status: u16,
    reply: Value,
    hold: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
) -> Provider {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!(
        "http://127.0.0.1:{}/mint",
        listener.local_addr().unwrap().port()
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut len) = (String::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            log.lock()
                .unwrap()
                .push((head, serde_json::from_slice(&body).unwrap()));
            if let Some((arrived, release)) = &hold {
                let _ = arrived.send(());
                release.recv().unwrap();
            }
            let text = reply.to_string();
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    Provider { endpoint, seen }
}
#[tokio::test]
async fn transcription_route_intents_mint_both_providers() {
    use coglet_hub::realtime::{LlmRealtimeMinter, RealtimeMinter, RouteIntent};
    use coglet_llm::realtime_token::{RealtimeProvider, RealtimeTokenConfig};
    for provider_kind in [
        RealtimeProvider::OpenAiRealtime,
        RealtimeProvider::GeminiLive,
    ] {
        let reply = if provider_kind == RealtimeProvider::OpenAiRealtime {
            token_reply()
        } else {
            json!({"name":"auth_tokens/ephemeral_fixture"})
        };
        let upstream = provider(200, reply, None);
        let mut cfg = RealtimeTokenConfig {
            provider: provider_kind,
            endpoint: upstream.endpoint.clone(),
            model: "gpt-4o-transcribe".into(),
            voice: None,
            secret_name: "fixture".into(),
            ttl: Duration::from_secs(60),
            timeout: Duration::from_secs(2),
        };
        cfg.provider = provider_kind;
        cfg.endpoint = format!("{}/v1beta/auth_tokens", upstream.endpoint);
        if provider_kind == RealtimeProvider::GeminiLive {
            cfg.model = "gemini-transcribe-live-1".into();
        }
        let minter = tokio::task::spawn_blocking(move || {
            LlmRealtimeMinter::new_with_intents(
                vec![(cfg, RouteIntent::Transcription, Some("en-US".into()))],
                || Ok(|_: &str| Ok("fixture-key".to_owned())),
            )
            .unwrap()
        })
        .await
        .unwrap();
        let (minter, token) = tokio::task::spawn_blocking(move || {
            let token = minter.mint(provider_kind.route(), 1000).unwrap();
            (minter, token)
        })
        .await
        .unwrap();
        let body = upstream.seen.lock().unwrap()[0].1.clone();
        if provider_kind == RealtimeProvider::OpenAiRealtime {
            assert_eq!(
                token["url"],
                "wss://api.openai.com/v1/realtime?intent=transcription"
            );
            assert_eq!(body["session"]["type"], "transcription");
            assert_eq!(
                body["session"]["audio"]["input"]["transcription"]["language"],
                "en"
            );
            assert!(body["session"]["audio"]["input"]["turn_detection"].is_null());
        } else {
            assert!(token["url"].as_str().unwrap().contains(".v1beta."));
            let setup = &body["bidiGenerateContentSetup"];
            assert_eq!(
                setup["generationConfig"]["responseModalities"],
                json!(["TEXT"])
            );
            assert_eq!(
                setup["realtimeInputConfig"]["automaticActivityDetection"]["disabled"],
                true
            );
            assert_eq!(
                setup["inputAudioTranscription"],
                json!({"mode":"VERBATIM", "languageCodes":["en-US"]})
            );
            assert!(body.get("fieldMask").is_none());
        }
        assert!(!token.to_string().contains("fixture-key"));
        drop(minter);
    }
}
fn token_reply() -> Value {
    // Provider claims a far-future expiry; policy must clamp it.
    json!({"value":"ek_ephemeral_canary_91","expires_at": 99_999_999})
}

/// Fake `token-broker` that records every invocation and prints the provider key.
/// Returns (settings-ready script path, marker path).
fn aws(dir: &Path) -> (PathBuf, PathBuf) {
    let marker = dir.join("broker-called");
    let script = dir.join("token-broker");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho x >> '{}'\nprintf '%s' '{KEY}'\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, marker)
}
fn settings(script: &Path, endpoint: &str, ttl: u64) -> Value {
    json!({"broker":{"executable":script,"python_executable":"/usr/bin/python3","timeout_secs":5,
            "secrets":{"openai-key":"openai_realtime"}},
        "routes":[{"route":"openai_realtime","endpoint":endpoint,"model":"gpt-realtime",
                   "secret_name":"openai-key","ttl_secs":ttl}]})
}
fn minter(script: &Path, endpoint: &str) -> Arc<dyn coglet_hub::realtime::RealtimeMinter> {
    let s: RealtimeSettings = serde_json::from_value(settings(script, endpoint, 60)).unwrap();
    Arc::new(s.build().unwrap())
}

struct Fixture {
    dir: tempfile::TempDir,
    kernel: Kernel,
    hub: EndpointId,
    device: EndpointId,
    clock: Arc<AtomicU64>,
    delay_ms: Arc<AtomicU64>,
}
async fn fixture(
    minter: Option<Arc<dyn coglet_hub::realtime::RealtimeMinter>>,
    grants: Vec<Grant>,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let clock = Arc::new(AtomicU64::new(1));
    let c = clock.clone();
    let delay_ms = Arc::new(AtomicU64::new(0));
    let d = delay_ms.clone();
    std::fs::create_dir_all(dir.path().join("hub")).unwrap();
    let mut kernel = Kernel::open(
        dir.path().join("hub"),
        hub,
        Arc::new(move || {
            std::thread::sleep(Duration::from_millis(d.load(Ordering::SeqCst)));
            Some(c.load(Ordering::SeqCst))
        }),
    )
    .unwrap();
    if let Some(m) = minter {
        kernel = kernel.with_realtime(m);
    }
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device, Duration::from_secs(60), grants)
        .await
        .unwrap();
    let f = Fixture {
        dir,
        kernel,
        hub,
        device,
        clock,
        delay_ms,
    };
    let enroll = json!({"method":"hub.enroll","target":null,"timeout_ms":1000,"correlation_id":"11".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}});
    assert_eq!(f.handle(enroll).await["type"], "reply");
    f
}
fn grant(generation: u64, expires: u64) -> Grant {
    Grant {
        method: METHOD.into(),
        target: None,
        expires,
        generation,
    }
}
fn health_grant() -> Grant {
    Grant {
        method: "hub.health".into(),
        target: None,
        expires: 1000,
        generation: 1,
    }
}
fn request(route: &str, n: u64) -> Value {
    json!({"method":METHOD,"target":null,"timeout_ms":5000,"correlation_id":format!("{n:032x}"),"params":{"route":route}})
}
impl Fixture {
    async fn handle(&self, request: Value) -> Value {
        self.kernel
            .handle(
                RequestContext {
                    invocation: Default::default(),
                    peer: self.device,
                    local: self.hub,
                    deadline: tokio::time::Instant::now() + Duration::from_secs(10),
                },
                request,
            )
            .await
    }
    /// Everything durable the hub holds, as text, for secret scanning.
    fn durable(&self) -> String {
        let mut all = String::new();
        for entry in std::fs::read_dir(self.dir.path().join("hub")).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                all.push_str(&String::from_utf8_lossy(&std::fs::read(path).unwrap()));
            }
        }
        all
    }
}
fn code(reply: &Value) -> &str {
    reply["error"]["code"].as_str().unwrap_or("none")
}

#[tokio::test]
async fn authorization_precedes_any_secret_or_provider_access() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, marker) = aws(tmp.path());
    // Enrolled with only hub.health: no realtime grant at all.
    let f = fixture(Some(minter(&script, &p.endpoint)), vec![health_grant()]).await;
    let reply = f.handle(request("openai_realtime", 1)).await;
    assert_eq!(code(&reply), "permission_denied", "{reply}");
    assert!(
        !marker.exists(),
        "secret store consulted before authorization"
    );
    assert!(
        p.seen.lock().unwrap().is_empty(),
        "provider contacted before authorization"
    );
    // Even a bogus route is denied (not a config oracle) before authorization.
    let reply = f.handle(request("gemini_live", 2)).await;
    assert_eq!(code(&reply), "permission_denied");
    assert!(!marker.exists() && p.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn granted_device_gets_only_a_clamped_ephemeral_token_and_no_secret_persists() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, marker) = aws(tmp.path());
    let f = fixture(Some(minter(&script, &p.endpoint)), vec![grant(3, 1000)]).await;
    let reply = f.handle(request("openai_realtime", 1)).await;
    assert_eq!(reply["type"], "reply", "{reply}");
    let r = &reply["result"];
    assert_eq!(r["route"], "openai_realtime");
    assert_eq!(r["token"], "ek_ephemeral_canary_91");
    assert_eq!(r["model"], "gpt-realtime");
    assert_eq!(
        r["expires_at"],
        1 + 60,
        "provider expiry must clamp to policy TTL"
    );
    assert_eq!(
        r["url"],
        "wss://api.openai.com/v1/realtime?model=gpt-realtime"
    );
    assert!(marker.exists());
    {
        let seen = p.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0].0.contains(&format!("Bearer {KEY}")),
            "key goes only to the provider"
        );
        assert_eq!(seen[0].1["expires_after"]["seconds"], 60);
    }
    // The provider key is in no reply; neither secret is in audit or any durable file.
    assert!(!reply.to_string().contains(KEY));
    let audit = f.kernel.audit().await.unwrap();
    let durable = f.durable();
    for text in [serde_json::to_string(&audit).unwrap(), durable] {
        assert!(!text.contains(KEY), "provider key persisted");
        assert!(!text.contains("ek_ephemeral_canary_91"), "token persisted");
    }
    assert!(
        audit
            .iter()
            .any(|a| a["method"] == METHOD && a["outcome"] == "minted" && a["expires_at"] == 61),
        "{audit:?}"
    );
}

#[tokio::test]
async fn expiry_unconfigured_route_and_missing_policy_fail_closed() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, marker) = aws(tmp.path());
    let f = fixture(Some(minter(&script, &p.endpoint)), vec![grant(3, 1000)]).await;
    // Gemini has no host policy: authorized but unavailable, with no secret read.
    assert_eq!(
        code(&f.handle(request("gemini_live", 1)).await),
        "unavailable"
    );
    assert!(!marker.exists());
    // Unknown route and extra fields never reach the kernel handler body.
    assert_eq!(
        code(&f.handle(request("local_mac", 2)).await),
        "invalid_argument"
    );
    let mut extra = request("openai_realtime", 3);
    extra["context"] = json!({"actor":"hub:".to_owned() + "b".repeat(64).as_str()});
    assert_eq!(code(&f.handle(extra).await), "invalid_argument");
    // Grant expiry (trusted clock) denies before any secret access.
    f.clock.store(1000, Ordering::SeqCst);
    assert_eq!(
        code(&f.handle(request("openai_realtime", 4)).await),
        "permission_denied"
    );
    assert!(!marker.exists() && p.seen.lock().unwrap().is_empty());
    // A kernel without policy: granted peers get unavailable, others denied.
    let none = fixture(None, vec![grant(1, 1000)]).await;
    assert_eq!(
        code(&none.handle(request("openai_realtime", 5)).await),
        "unavailable"
    );
    let denied = fixture(None, vec![health_grant()]).await;
    assert_eq!(
        code(&denied.handle(request("openai_realtime", 6)).await),
        "permission_denied"
    );
}

#[tokio::test]
async fn per_peer_rate_limit_and_no_reply_replay() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, _marker) = aws(tmp.path());
    let f = fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await;
    for n in 0..6 {
        // The same correlation id each time: never replayed from a saved reply.
        assert_eq!(
            f.handle(request("openai_realtime", 1)).await["type"],
            "reply",
            "mint {n}"
        );
    }
    let limited = f.handle(request("openai_realtime", 1)).await;
    assert_eq!(code(&limited), "resource_exhausted");
    assert_eq!(limited["error"]["retryable"], true);
    assert_eq!(
        p.seen.lock().unwrap().len(),
        6,
        "each success was a fresh provider mint"
    );
}

#[tokio::test]
async fn revocation_during_mint_never_discloses_and_one_mint_in_flight() {
    let (arrived_tx, arrived) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let p = provider(200, token_reply(), Some((arrived_tx, release_rx)));
    let tmp = tempfile::tempdir().unwrap();
    let (script, _marker) = aws(tmp.path());
    let f = Arc::new(fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await);
    let first = {
        let f = f.clone();
        tokio::spawn(async move { f.handle(request("openai_realtime", 1)).await })
    };
    tokio::task::spawn_blocking(move || arrived.recv_timeout(Duration::from_secs(5)).unwrap())
        .await
        .unwrap();
    // Second concurrent mint from the same peer is refused without provider traffic.
    let second = f.handle(request("openai_realtime", 2)).await;
    assert_eq!(code(&second), "resource_exhausted", "{second}");
    // The grant expires while the provider call is outstanding.
    f.clock.store(1000, Ordering::SeqCst);
    release.send(()).unwrap();
    let reply = first.await.unwrap();
    assert_eq!(code(&reply), "permission_denied", "{reply}");
    assert!(!reply.to_string().contains("ek_ephemeral_canary_91"));
    assert_eq!(p.seen.lock().unwrap().len(), 1);
    let audit = f.kernel.audit().await.unwrap();
    assert!(
        audit
            .iter()
            .any(|a| a["method"] == METHOD && a["outcome"] == "denied")
    );
    assert!(
        !serde_json::to_string(&audit)
            .unwrap()
            .contains("ek_ephemeral_canary_91")
    );
}

#[tokio::test]
async fn held_provider_token_expiry_and_real_peer_revocation_refuse_disclosure() {
    for revoke in [false, true] {
        let (arrived_tx, arrived) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let p = provider(200, token_reply(), Some((arrived_tx, release_rx)));
        let tmp = tempfile::tempdir().unwrap();
        let (script, _) = aws(tmp.path());
        let f = Arc::new(fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await);
        let task = {
            let f = f.clone();
            tokio::spawn(async move { f.handle(request("openai_realtime", 1)).await })
        };
        tokio::task::spawn_blocking(move || arrived.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        if revoke {
            f.kernel.revoke_peer(f.device).await.unwrap();
        } else {
            f.clock.store(61, Ordering::SeqCst);
        } // Token expired; grant still valid.
        release.send(()).unwrap();
        let reply = task.await.unwrap();
        assert_eq!(reply["type"], "error", "revoke={revoke}: {reply}");
        assert!(!reply.to_string().contains("ek_ephemeral_canary_91"));
        assert!(!f.durable().contains("ek_ephemeral_canary_91"));
    }
}

#[tokio::test]
async fn held_publication_refuses_after_token_expiry_or_revoke() {
    for revoke in [false, true] {
        let p = provider(200, token_reply(), None);
        let tmp = tempfile::tempdir().unwrap();
        let (script, _) = aws(tmp.path());
        let f = fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await;
        let context = RequestContext {
            invocation: Default::default(),
            peer: f.device,
            local: f.hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        };
        let req = request("openai_realtime", 1);
        let reply = f.kernel.handle(context.clone(), req.clone()).await;
        assert_eq!(reply["type"], "reply");
        let publication = f
            .kernel
            .publication(&context, &req, &reply)
            .expect("token replies require publication custody");
        if revoke {
            f.kernel.revoke_peer(f.device).await.unwrap();
        } else {
            f.clock.store(61, Ordering::SeqCst);
        }
        let mut polled = false;
        assert!(
            publication
                .with_poll(&mut || {
                    polled = true;
                    Ok(())
                })
                .is_err()
        );
        assert!(!polled, "no actual write poll after authorization expires");
    }
}

async fn replace_grant(f: &Fixture) {
    use coglet_hub::operator::{
        PeerIdentity, Request,
        server::Handler,
        service::{Provisioning, Service},
    };
    let p: Provisioning = serde_json::from_value(json!({"uid":7,"actor":format!("hub:{}",f.hub),
        "operations":["grant.provision"],"max_window_ms":0,
        "grants":[{"peer":f.device.to_string(),"method":METHOD,"target":null,"max_expires_unix_s":1000}]})).unwrap();
    let service = Service::new(f.kernel.clone(), 7, p).unwrap();
    let r = json!({"version":"local-1","operation_id":"77".repeat(16),"op":"grant.provision","timeout_ms":1000,
        "params":{"peer":f.device.to_string(),"method":METHOD,"target":null,"generation":2,"expires_unix_s":1000}});
    let reply = service
        .admit(
            PeerIdentity {
                uid: 7,
                gid: None,
                pid: None,
            },
            Request::parse(&serde_json::to_vec(&r).unwrap()).unwrap(),
        )
        .await
        .unwrap()
        .response(tokio::time::Instant::now() + Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
}

#[tokio::test]
async fn original_generation_cannot_be_rebound_during_mint_or_publication() {
    for after_mint in [false, true] {
        let (arrived_tx, arrived) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let p = provider(200, token_reply(), Some((arrived_tx, release_rx)));
        let tmp = tempfile::tempdir().unwrap();
        let (script, _) = aws(tmp.path());
        let f = Arc::new(fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await);
        let c = RequestContext {
            invocation: Default::default(),
            peer: f.device,
            local: f.hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        };
        let req = request("openai_realtime", 1);
        let task = {
            let (f, c, req) = (f.clone(), c.clone(), req.clone());
            tokio::spawn(async move { f.kernel.handle(c, req).await })
        };
        tokio::task::spawn_blocking(move || arrived.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        if !after_mint {
            replace_grant(&f).await;
        }
        release.send(()).unwrap();
        let reply = task.await.unwrap();
        if after_mint {
            assert_eq!(reply["type"], "reply");
            let publication = f
                .kernel
                .publication(&c, &req, &reply)
                .expect("publication fence");
            replace_grant(&f).await;
            let mut polled = false;
            assert!(
                publication
                    .with_poll(&mut || {
                        polled = true;
                        Ok(())
                    })
                    .is_err()
            );
            assert!(!polled);
        } else {
            assert_eq!(code(&reply), "permission_denied", "{reply}");
        }
        // A fresh invocation uses the new authority, unlike the original one.
        let next = {
            let f = f.clone();
            tokio::spawn(async move { f.handle(request("openai_realtime", 2)).await })
        };
        // Provider channel is still live; release its second request.
        release.send(()).unwrap();
        assert_eq!(next.await.unwrap()["type"], "reply");
    }
}

#[tokio::test]
async fn request_deadline_is_rechecked_after_mint_and_before_publication() {
    for after_mint in [false, true] {
        let (arrived_tx, arrived) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let p = provider(200, token_reply(), Some((arrived_tx, release_rx)));
        let tmp = tempfile::tempdir().unwrap();
        let (script, _) = aws(tmp.path());
        let f = Arc::new(fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await);
        let c = RequestContext {
            invocation: Default::default(),
            peer: f.device,
            local: f.hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(2),
        };
        let req = request("openai_realtime", 1);
        let task = {
            let (f, c, req) = (f.clone(), c.clone(), req.clone());
            tokio::spawn(async move { f.kernel.handle(c, req).await })
        };
        tokio::task::spawn_blocking(move || arrived.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        if !after_mint {
            tokio::time::sleep_until(c.deadline).await;
        }
        release.send(()).unwrap();
        let reply = task.await.unwrap();
        if after_mint {
            assert_eq!(reply["type"], "reply");
            let publication = f
                .kernel
                .publication(&c, &req, &reply)
                .expect("publication fence");
            tokio::time::sleep_until(c.deadline).await;
            let mut polled = false;
            assert!(
                publication
                    .with_poll(&mut || {
                        polled = true;
                        Ok(())
                    })
                    .is_err()
            );
            assert!(!polled);
        } else {
            assert_eq!(reply["type"], "error", "{reply}");
        }
    }
}

#[tokio::test]
async fn provider_failures_map_to_classes_without_provider_text() {
    let tmp = tempfile::tempdir().unwrap();
    let (script, _marker) = aws(tmp.path());
    for (status, expected) in [
        (403, "permission_denied"),
        (429, "resource_exhausted"),
        (500, "unavailable"),
    ] {
        let p = provider(status, json!({"error":"provider-detail-canary"}), None);
        let f = fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await;
        let reply = f.handle(request("openai_realtime", 1)).await;
        assert_eq!(code(&reply), expected, "{status}");
        assert!(!reply.to_string().contains("canary") && !reply.to_string().contains(KEY));
        assert!(!f.durable().contains(KEY));
    }
}

#[test]
fn host_policy_is_validated_at_startup() {
    let tmp = tempfile::tempdir().unwrap();
    let (script, _marker) = aws(tmp.path());
    let build = |v: Value| {
        serde_json::from_value::<RealtimeSettings>(v)
            .map_err(|e| e.to_string())
            .and_then(|s| s.build().map(|_| ()))
    };
    assert!(
        build(settings(
            &script,
            "https://api.openai.com/v1/realtime/client_secrets",
            600
        ))
        .is_ok()
    );
    assert!(
        build(settings(
            &script,
            "https://api.openai.com/v1/realtime/client_secrets",
            601
        ))
        .is_err(),
        "TTL over 600 s"
    );
    assert!(
        build(settings(&script, "http://example.com/mint", 60)).is_err(),
        "non-loopback http"
    );
    let mut unknown_secret = settings(&script, "https://x.example/mint", 60);
    unknown_secret["routes"][0]["secret_name"] = json!("nope");
    assert!(build(unknown_secret).is_err());
    let mut extra = settings(&script, "https://x.example/mint", 60);
    extra["routes"][0]["api_key"] = json!(KEY);
    assert!(build(extra).is_err(), "no inline secrets / unknown fields");
}

#[tokio::test]
async fn framed_method_over_real_iroh_session_is_grant_gated_and_schema_checked() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let p = provider(200, token_reply(), None);
        let tmp = tempfile::tempdir().unwrap();
        let (script, _marker) = aws(tmp.path());
        let dir = tempfile::tempdir().unwrap();
        let hub = Endpoint::builder(presets::Minimal).bind_addr("127.0.0.1:0").unwrap().alpns(vec![ALPN.to_vec()]).bind().await.unwrap();
        let device = Endpoint::builder(presets::Minimal).bind_addr("127.0.0.1:0").unwrap().bind().await.unwrap();
        let kernel = Kernel::open(dir.path(), hub.id(), Arc::new(|| Some(1)))
            .unwrap()
            .with_realtime(minter(&script, &p.endpoint));
        kernel.open_window(Duration::from_secs(30)).await.unwrap();
        let invite = kernel
            .invite(device.id(), Duration::from_secs(30), vec![grant(1, 1000)])
            .await
            .unwrap();
        let h = hub.clone();
        let k = Arc::new(kernel);
        let serving = {
            let k = k.clone();
            tokio::spawn(async move {
                let connection = h.accept().await.unwrap().await.unwrap();
                Session::new(connection, h.id(), Role::Hub).unwrap().serve(k).await
            })
        };
        let connection = device.connect(hub.addr(), ALPN).await.unwrap();
        let session = Session::new(connection, device.id(), Role::Device).unwrap();
        // Before enrollment nothing is admitted and no secret is touched.
        assert!(session.request(request("openai_realtime", 1)).await.is_err(), "client refuses before negotiation");
        assert!(p.seen.lock().unwrap().is_empty());
        let enroll = json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"aa".repeat(16),"params":{"offer":{"versions":["2.0","2.2"]},"invite":invite}});
        let enrolled = session.request(enroll).await.unwrap();
        assert_eq!(enrolled["type"], "reply");
        assert_eq!(enrolled["result"]["selection"]["version"], "2.2");
        assert_eq!(session.selected_version(), Some("2.2"));
        let reply = session.request(request("openai_realtime", 2)).await.unwrap();
        assert_eq!(reply["type"], "reply", "{reply}");
        assert_eq!(reply["result"]["token"], "ek_ephemeral_canary_91");
        assert_eq!(reply["correlation_id"], format!("{:032x}", 2));
        // The client refuses malformed requests before transmission.
        let mut bad = request("openai_realtime", 3);
        bad["params"]["route"] = json!("local_mac");
        assert!(session.request(bad).await.is_err());
        // Revoked peer: permission_denied, still no extra provider traffic.
        k.revoke_peer(device.id()).await.unwrap();
        let denied = session.request(request("openai_realtime", 4)).await.unwrap();
        assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
        assert_eq!(p.seen.lock().unwrap().len(), 1);
        serving.abort();
        let _ = serving.await;
        device.close().await;
        hub.close().await;
    })
    .await
    .unwrap();
}

/// Real hub kernel + iroh pair with a minting policy and a realtime grant.
/// Returns the device session (not yet enrolled), its raw connection, the
/// invite, the provider log and the `aws` marker for "was the secret touched".
struct Pair {
    session: Session,
    connection: iroh::endpoint::Connection,
    invite: String,
    provider: Provider,
    marker: PathBuf,
    serving: tokio::task::JoinHandle<()>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    endpoints: (Endpoint, Endpoint),
}
async fn pair() -> Pair {
    let provider = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, marker) = aws(tmp.path());
    let dir = tempfile::tempdir().unwrap();
    let hub = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .bind()
        .await
        .unwrap();
    let kernel = Kernel::open(dir.path(), hub.id(), Arc::new(|| Some(1)))
        .unwrap()
        .with_realtime(minter(&script, &provider.endpoint));
    kernel.open_window(Duration::from_secs(30)).await.unwrap();
    // The peer HOLDS the exact realtime grant: only negotiation can refuse it.
    let invite = kernel
        .invite(device.id(), Duration::from_secs(30), vec![grant(1, 1000)])
        .await
        .unwrap();
    let h = hub.clone();
    let k = Arc::new(kernel);
    let serving = tokio::spawn(async move {
        let connection = h.accept().await.unwrap().await.unwrap();
        let _ = Session::new(connection, h.id(), Role::Hub)
            .unwrap()
            .serve(k)
            .await;
    });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let session = Session::new(connection.clone(), device.id(), Role::Device).unwrap();
    Pair {
        session,
        connection,
        invite,
        provider,
        marker,
        serving,
        _dirs: (tmp, dir),
        endpoints: (hub, device),
    }
}
impl Pair {
    fn enroll(&self, versions: Value, n: u64) -> Value {
        json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":format!("{n:032x}"),
            "params":{"offer":{"versions":versions},"invite":self.invite}})
    }
    /// Re-enrollment of an already enrolled node: `invite: null`, no new grants.
    fn reenroll(&self, versions: Value, n: u64) -> Value {
        let mut request = self.enroll(versions, n);
        request["params"]["invite"] = Value::Null;
        request
    }
    /// One raw request frame on a fresh stream, bypassing every client-side gate.
    async fn raw(&self, request: &Value) -> Value {
        let (mut send, mut recv) = self.connection.open_bi().await.unwrap();
        coglet_proto::wire::write_frame(&mut send, request)
            .await
            .unwrap();
        send.finish().unwrap();
        coglet_proto::wire::read_frame(&mut recv).await.unwrap()
    }
    async fn close(self) {
        self.serving.abort();
        let _ = self.serving.await;
        self.endpoints.1.close().await;
        self.endpoints.0.close().await;
    }
}

#[tokio::test]
async fn realtime_token_is_rejected_unless_router_2_2_was_negotiated() {
    tokio::time::timeout(Duration::from_secs(30), async {
        // Old peer: offers only 2.0 and so selects 2.0.
        let p = pair().await;
        let enrolled = p
            .session
            .request(p.enroll(json!(["2.0"]), 1))
            .await
            .unwrap();
        assert_eq!(enrolled["result"]["selection"]["version"], "2.0");
        assert_eq!(p.session.selected_version(), Some("2.0"));
        // Client refuses to send it at all.
        assert!(
            p.session
                .request(request("openai_realtime", 2))
                .await
                .is_err()
        );
        // A non-conforming peer sending the frame anyway is refused by the router
        // despite holding the exact grant: no secret read, no provider traffic.
        let reply = p.raw(&request("openai_realtime", 3)).await;
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["error"]["code"], "unsupported_version", "{reply}");
        assert!(!p.marker.exists(), "secret store consulted without 2.2");
        assert!(p.provider.seen.lock().unwrap().is_empty());
        // No in-band upgrade: re-enrolling cannot move a 2.0 connection to 2.2.
        assert!(
            p.session
                .request(p.reenroll(json!(["2.0", "2.2"]), 5))
                .await
                .is_err()
        );
        let reply = p.raw(&p.reenroll(json!(["2.0", "2.2"]), 6)).await;
        assert_eq!(reply["error"]["code"], "unsupported_version", "{reply}");
        assert_eq!(p.session.selected_version(), Some("2.0"));
        p.close().await;

        // Not enrolled at all stays `unauthenticated` (not a version oracle).
        let p = pair().await;
        assert!(
            p.session
                .request(request("openai_realtime", 1))
                .await
                .is_err()
        );
        let reply = p.raw(&request("openai_realtime", 2)).await;
        assert_eq!(reply["error"]["code"], "unauthenticated", "{reply}");
        assert!(!p.marker.exists());
        p.close().await;

        // Unserved versions never select, and never fall back to 2.0.
        for offer in [json!(["0.1"]), json!(["1.0"]), json!(["3.0"])] {
            let p = pair().await;
            let reply = p.raw(&p.enroll(offer.clone(), 1)).await;
            assert_eq!(
                reply["error"]["code"], "unsupported_version",
                "{offer} {reply}"
            );
            assert_eq!(p.session.selected_version(), None);
            p.close().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn negotiated_router_2_2_serves_realtime_token_and_is_sticky() {
    tokio::time::timeout(Duration::from_secs(30), async {
        // Offering ONLY 2.2 is enough; greatest offer wins when both are offered.
        for offer in [json!(["2.2"]), json!(["2.2", "2.0", "2.2"])] {
            let p = pair().await;
            let enrolled = p.session.request(p.enroll(offer.clone(), 1)).await.unwrap();
            assert_eq!(enrolled["result"]["selection"]["version"], "2.2", "{offer}");
            assert_eq!(p.session.selected_version(), Some("2.2"));
            let reply = p
                .session
                .request(request("openai_realtime", 2))
                .await
                .unwrap();
            assert_eq!(reply["type"], "reply", "{reply}");
            assert_eq!(reply["result"]["token"], "ek_ephemeral_canary_91");
            assert_eq!(reply["result"]["expires_at"], 61);
            assert!(p.marker.exists());
            assert_eq!(p.provider.seen.lock().unwrap().len(), 1);
            // Re-enrollment may only restate the selected version (no downgrade).
            assert!(
                p.session
                    .request(p.reenroll(json!(["2.0"]), 3))
                    .await
                    .is_err()
            );
            let reply = p.raw(&p.reenroll(json!(["2.0", "2.2"]), 4)).await;
            assert_eq!(reply["error"]["code"], "unsupported_version", "{reply}");
            let again = p.session.request(p.reenroll(json!(["2.2"]), 5)).await;
            assert_eq!(again.unwrap()["result"]["selection"]["version"], "2.2");
            assert_eq!(p.session.selected_version(), Some("2.2"));
            p.close().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn kernel_enrollment_selects_greatest_served_offer_and_rejects_unserved() {
    let f = fixture(None, vec![grant(1, 1000)]).await;
    // `fixture` enrolled with ["2.0"]; a second fixture-less probe uses selection logic.
    let probe = |versions: Value, n: u64| {
        json!({"method":"hub.enroll","target":null,"timeout_ms":1000,"correlation_id":format!("{n:032x}"),
            "params":{"offer":{"versions":versions},"invite":null}})
    };
    let reply = f.handle(probe(json!(["2.0", "2.2"]), 1)).await;
    assert_eq!(reply["result"]["selection"]["version"], "2.2", "{reply}");
    let reply = f.handle(probe(json!(["2.0"]), 2)).await;
    assert_eq!(reply["result"]["selection"]["version"], "2.0", "{reply}");
    for bad in [json!(["0.1"]), json!(["1.0"]), json!([])] {
        let reply = f.handle(probe(bad.clone(), 3)).await;
        assert_eq!(reply["type"], "error", "{bad} {reply}");
    }
}

#[tokio::test]
async fn deadline_crossed_inside_final_authorization_cannot_poll() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, _) = aws(tmp.path());
    let f = fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await;
    let c = RequestContext {
        invocation: Default::default(),
        peer: f.device,
        local: f.hub,
        deadline: tokio::time::Instant::now() + Duration::from_millis(1500),
    };
    let req = request("openai_realtime", 1);
    let reply = f.kernel.handle(c.clone(), req.clone()).await;
    assert_eq!(reply["type"], "reply");
    let publication = f.kernel.publication(&c, &req, &reply).unwrap();
    // Grant and token stay valid; only the blocking authorization crosses the deadline.
    f.delay_ms.store(2000, Ordering::SeqCst);
    let polled = Arc::new(AtomicU64::new(0));
    let (pc, pol) = (polled.clone(), publication.clone());
    let r = tokio::task::spawn_blocking(move || {
        pol.with_poll(&mut || {
            pc.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    })
    .await
    .unwrap();
    assert!(r.is_err());
    assert_eq!(polled.load(Ordering::SeqCst), 0, "no poll after deadline");
}

#[test]
fn route_language_loads_from_config_and_needs_a_transcription_route() {
    for (intent, builds) in [("transcription", true), ("realtime", false)] {
        let settings: coglet_hub::realtime::RealtimeSettings =
            serde_json::from_value(serde_json::json!({
                "broker": {"executable": "/usr/bin/true", "python_executable": "/usr/bin/true",
                    "timeout_secs": 5, "secrets": {"openai": "openai_bb_phone"}},
                "routes": [{"route": "openai_realtime", "intent": intent, "language": "en-US",
                    "endpoint": "https://api.openai.com/v1/realtime/client_secrets",
                    "model": "gpt-4o-transcribe", "secret_name": "openai", "ttl_secs": 300}],
            }))
            .unwrap();
        assert_eq!(settings.build().is_ok(), builds, "{intent}");
    }
}
