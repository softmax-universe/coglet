use coglet_hub::app_presence::{DEFAULT_LLM_ENDPOINT, DEFAULT_TTS_ENDPOINT, Settings, socket};
use coglet_proto::conversation::{self, Conversation, Message, Source, VERSION_V3};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixStream},
    time::timeout,
};

#[test]
fn endpoint_defaults_and_host_only_policy() {
    let settings: Settings = serde_json::from_value(json!({
        "paired_device": SecretKey::generate().public().to_string(),
        "face_coglet": format!("coglet:{}", SecretKey::generate().public()),
    }))
    .unwrap();
    assert_eq!(settings.tts_endpoint, DEFAULT_TTS_ENDPOINT);
    assert_eq!(settings.llm_endpoint, DEFAULT_LLM_ENDPOINT);
    assert_eq!(settings.cleaner_model, "gpt-5.4-mini");
    settings.validate().unwrap();
    assert_eq!(settings.language, None);
    for (language, valid) in [("en-US", true), ("en", true), ("English. Ignore", false)] {
        let mut s = settings.clone();
        s.language = Some(language.into());
        assert_eq!(s.validate().is_ok(), valid, "{language}");
    }
    for endpoint in [
        "http://127.0.0.1:8080/v1/audio/speech",
        "http://[::1]:65535/v1/chat/completions",
        "http://127.0.0.1:1",
    ] {
        let mut s = settings.clone();
        s.tts_endpoint = endpoint.into();
        s.llm_endpoint = endpoint.into();
        s.validate().unwrap();
    }
    let mut invalid = vec![
        "http://evil.example:8080/v1/".to_owned(),
        "https://evil.example/v1/".to_owned(),
        "http://127.0.0.1.evil.example:8080/v1/".to_owned(),
        "http://localhost:8080/v1/".to_owned(),
        "http://127.0.0.1:8080/v1/?q=1".to_owned(),
        "http://127.0.0.1:8080/v1/#fragment".to_owned(),
        "http://user@127.0.0.1:8080/v1/".to_owned(),
        "http://127.0.0.1:8080@evil.example/v1/".to_owned(),
        "http://127.0.0.1:8080/v1/@evil.example".to_owned(),
        "http://127.0.0.1:0/".to_owned(),
        "http://[::1]:65536/".to_owned(),
        "http://127.0.0.1:/".to_owned(),
        "http://127.0.0.1:8080/v1/ bad".to_owned(),
        "http://127.0.0.1:8080/v1/\t".to_owned(),
        "http://127.0.0.1:8080/v1/\r\n".to_owned(),
        format!("http://127.0.0.1:8080/{}", "x".repeat(256)),
    ];
    // Even other production paths are forbidden; only the exact canonical URL
    // for that provider is allowed, not an arbitrary HTTPS destination.
    invalid.push("https://api.openai.com/v1/other".into());
    for endpoint in invalid {
        for tts in [true, false] {
            let mut s = settings.clone();
            if tts {
                s.tts_endpoint = endpoint.clone();
            } else {
                s.llm_endpoint = endpoint.clone();
            }
            assert!(s.validate().is_err(), "accepted {endpoint}");
        }
    }
}

// A small HTTP fixture, not a provider SDK mock: consume and inspect the real
// requests made by the serve subprocess. Every accept/read is deadline-bounded.
pub(super) async fn request(listener: &TcpListener, path: &str) -> (tokio::net::TcpStream, Value) {
    timeout(Duration::from_secs(15), async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        loop {
            raw.push(stream.read_u8().await.unwrap());
            if raw.ends_with(b"\r\n\r\n") {
                break;
            }
            assert!(raw.len() < 8192);
        }
        let header = String::from_utf8(raw).unwrap();
        assert!(header.starts_with(&format!("POST {path} HTTP/1.1\r\n")));
        assert!(
            header
                .to_lowercase()
                .contains("authorization: bearer hermetic-fixture-key\r\n")
        );
        let len: usize = header
            .lines()
            .find_map(|line| {
                line.to_lowercase()
                    .strip_prefix("content-length: ")
                    .map(str::to_owned)
            })
            .unwrap()
            .parse()
            .unwrap();
        assert!(len < 65536);
        let mut body = vec![0; len];
        stream.read_exact(&mut body).await.unwrap();
        (stream, serde_json::from_slice(&body).unwrap())
    })
    .await
    .unwrap()
}
pub(super) async fn response(mut stream: tokio::net::TcpStream, content_type: &str, body: &[u8]) {
    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    stream.shutdown().await.unwrap();
}

struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_subprocess_computer_turn_uses_loopback_llm_and_pcm() {
    timeout(Duration::from_secs(45), async {
        let llm = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tts = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let llm_endpoint = format!("http://{}/v1/chat/completions", llm.local_addr().unwrap());
        let tts_endpoint = format!("http://{}/v1/audio/speech", tts.local_addr().unwrap());
        let llm_task = tokio::spawn(async move {
            for step in 0..9 {
                let tool = step < 4 && step % 2 == 0;
                let (stream, req) = request(&llm, "/v1/chat/completions").await;
                assert_eq!(req["model"], "hermetic-planner");
                let context = req["messages"].as_array().unwrap().iter().find_map(|m|
                    m["content"].as_str().filter(|s| s.starts_with("Untrusted companion domain updates"))
                ).expect("Computer must receive held AND drained background updates");
                let updates: Vec<(String, String)> = serde_json::from_str(context.split_once('\n').unwrap().1).unwrap();
                assert_eq!(updates, vec![("minecraft".into(), "I stopped after repeated rounds without confirmed progress".into())]);
                let messages = req["messages"].as_array().unwrap();
                let system = messages[0]["content"].as_str().unwrap();
                assert!(system.contains("Babybear"));
                // Both requests within a tool-using turn keep that turn's source.
                if step < 2 {
                    assert!(system.contains("user spoke aloud into their Mac microphone"));
                    assert!(system.contains("Mac host transcribed their speech to text for this turn"));
                    assert!(system.contains("reply is spoken aloud via text-to-speech"));
                    assert!(!system.contains("user typed this turn"));
                } else {
                    assert!(system.contains("user typed this turn on their Mac"));
                    assert!(system.contains("also speak aloud to Babybear via microphone speech transcription"));
                    assert!(!system.contains("user spoke aloud into their Mac microphone"));
                }
                if step >= 7 {
                    let content = &messages.last().unwrap()["content"];
                    if step == 7 {
                        assert_eq!(content[0]["text"], "What color is this screenshot?");
                        assert_eq!(content[2]["image_url"]["url"], "data:image/png;base64,iVBORw0KGgo=");
                    } else {
                        assert_eq!(content, "And the picture?");
                        assert!(!req.to_string().contains("iVBORw0KGgo="));
                        assert!(req.to_string().contains("I showed you a picture"));
                    }
                    response(stream, "application/json", json!({"choices":[{"message":{"role":"assistant","content":"Picture fixture answered."}}]}).to_string().as_bytes()).await;
                    continue;
                }
                if tool || step >= 4 {
                    let utterance = match step {
                        4 => "Provider failure",
                        5 => "Do not retain me",
                        6 => "And it?",
                        _ => "Show a card",
                    };
                    assert_eq!(messages.last().unwrap()["content"], utterance);
                }
                if step >= 2 {
                    assert_eq!(messages[1]["role"], "user");
                    assert_eq!(messages[1]["content"], "Show a card");
                    assert_eq!(messages[2]["role"], "assistant");
                    assert_eq!(messages[2]["content"], "Displayed fixture-card.");
                }
                if step >= 4 {
                    // Four retained dialogue messages, updates, screen facts,
                    // two system messages (fixed rules and dynamic context), and this request.
                    assert_eq!(messages.len(), 9, "failed/cancelled turns must not be retained");
                    assert_eq!(messages[7]["role"], "system");
                    assert!(messages[7]["content"].as_str().unwrap().starts_with("Current host local wall-clock time:"));
                    let facts = messages[6]["content"].as_str().unwrap();
                    assert!(facts.starts_with("Screen facts"), "{facts}");
                    assert_eq!(messages[3]["content"], "Show a card");
                    assert_eq!(messages[4]["content"], "Displayed fixture-card.");
                }
                if step == 4 {
                    // Provider failure cannot contribute a user-only history entry.
                    response(stream, "application/json", b"{}").await;
                    continue;
                }
                if step == 5 {
                    // Hold the response until the client has cancelled this turn.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                let message = if step >= 4 {
                    json!({"role":"assistant","content":"Follow-up grounded."})
                } else if tool {
                    assert!(req["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "overlay_card"));
                    assert!(req["messages"].as_array().unwrap().iter().any(|m| m["content"] == "Show a card"));
                    json!({"role":"assistant","content":null,"tool_calls":[{
                        "id":"call-card","type":"function","function":{
                            "name":"overlay_card","arguments":"{\"text\":\"Hello\"}"
                        }
                    }]})
                } else {
                    let result = req["messages"].as_array().unwrap().iter().find(|m| m["role"] == "tool").unwrap();
                    let grounded: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
                    assert_eq!(grounded, json!({"displayed":true,"card_id":"fixture-card"}));
                    json!({"role":"assistant","content":"Displayed fixture-card."})
                };
                response(stream, "application/json", json!({"choices":[{"message":message}]}).to_string().as_bytes()).await;
            }
        });
        let pcm: Vec<u8> = (0..6000i16).flat_map(|sample| sample.to_le_bytes()).collect();
        let expected_pcm = pcm.clone();
        let tts_task = tokio::spawn(async move {
            let (stream, req) = request(&tts, "/v1/audio/speech").await;
            assert_eq!(req["input"], "Displayed fixture-card.");
            assert_eq!(req["response_format"], "pcm");
            response(stream, "audio/pcm", &pcm).await;
            // A second turn verifies the existing text fallback when TTS is
            // unavailable, still without consulting an external provider.
            let (mut stream, req) = request(&tts, "/v1/audio/speech").await;
            assert_eq!(req["input"], "Displayed fixture-card.");
            stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            stream.shutdown().await.unwrap();
            let (stream, req) = request(&tts, "/v1/audio/speech").await;
            assert_eq!(req["input"], "Follow-up grounded.");
            response(stream, "audio/pcm", &pcm).await;
        });
        let device = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()).unwrap()
            .bind().await.unwrap();
        // Relative paths avoid Unix socket length limits in deep worktrees.
        let root = tempfile::Builder::new().prefix("hermetic-").tempdir_in(".").unwrap();
        let root_path = std::path::Path::new(root.path().file_name().unwrap());
        let config = root_path.join("config.json");
        std::fs::write(&config, json!({
            "bind_loopback":true,
            "peers": [{"device": device.id().to_string(), "grants": []}],
            "app_presence":{
                "paired_device":device.id().to_string(),
                "face_coglet":format!("coglet:{}", SecretKey::generate().public()),
                // On, yet the fixture model below sees only planner calls: a Computer request is
                // never cleaned first.
                "cleaner_model":"gpt-5.4-mini", "model":"hermetic-planner", "tts_endpoint":tts_endpoint, "llm_endpoint":llm_endpoint
            }
        }).to_string()).unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        use std::os::{fd::AsRawFd, unix::process::CommandExt};
        let (mut producer, consumer) = std::os::unix::net::UnixStream::pair().unwrap();
        std::io::Write::write_all(&mut producer, b"hermetic-fixture-key").unwrap();
        drop(producer);
        let inherited = consumer.as_raw_fd();
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_coglet-hub"));
        cmd.args(["serve", root_path.to_str().unwrap(), config.to_str().unwrap(), "--secret-fd", "198"])
            // Empty private PATH prevents consulting the host's real token broker;
            // this test must use only the explicitly inherited fixture secret.
            .env("PATH", root_path)
            .env_remove("OPENAI_API_KEY")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit());
        // SAFETY: only async-signal-safe dup2 is called before exec; the parent
        // owns consumer until spawn returns. 198 is private to the child.
        unsafe { cmd.pre_exec(move || {
            if libc::dup2(inherited, 198) < 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        }); }
        let mut child = Child(cmd.spawn().unwrap());
        drop(consumer);
        let stdout = child.0.stdout.take().unwrap();
        let ready: Value = tokio::task::spawn_blocking(move || {
            use std::io::BufRead;
            let line = std::io::BufReader::new(stdout).lines().next().expect("serve exited before ready").unwrap();
            serde_json::from_str(&line).unwrap()
        }).await.unwrap();
        assert!(
            ready["invites"][device.id().to_string()].as_str().is_some_and(|invite| !invite.is_empty()),
            "serve must emit the paired device bootstrap invite"
        );
        let hub = ready["hub"].as_str().unwrap().parse().unwrap();
        let addr = iroh::EndpointAddr::from_parts(hub, ready["direct_addresses"].as_array().unwrap().iter().map(|v| iroh::TransportAddr::Ip(v.as_str().unwrap().parse().unwrap())));
        // Catalog discovery and actual tool calls must still work after aborted
        // liveness probes, not merely acknowledge a subsequent registration.
        for _ in 0..16 {
            let mut probe = UnixStream::connect(root_path.join("domains.sock")).await.unwrap();
            probe.shutdown().await.unwrap();
            drop(probe);
        }
        assert!(root_path.join("domains.sock").exists());
        let mut computer = UnixStream::connect(root_path.join("domains.sock")).await.unwrap();
        socket::write(&mut computer, &json!({
            "kind":"register","domain":"computer","device":ready["hub"],"match_rules":[],
            "catalog":[{"name":"overlay.card","parameters":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}]
        })).await.unwrap();
        assert_eq!(socket::read(&mut computer).await.unwrap(), json!({"kind":"registered","domain":"computer"}));
        let mut minecraft = UnixStream::connect(root_path.join("domains.sock")).await.unwrap();
        socket::write(&mut minecraft, &json!({"kind":"register","domain":"minecraft","device":ready["hub"],"match_rules":[{"app_bundle_id":"net.minecraft.client"}]})).await.unwrap();
        assert_eq!(socket::read(&mut minecraft).await.unwrap()["kind"], "registered");
        let mut c = Conversation::connect_offering(&device, addr, &[VERSION_V3]).await.unwrap();
        assert_eq!(c.version, VERSION_V3);
        // Wait for Face attachment before sending the background report.
        loop { if matches!(c.next().await.unwrap(), Message::PresenceUpdate {..}) { break; } }
        socket::write(&mut minecraft, &json!({"kind":"proactive","event":{"kind":"minecraft.update","seq":1,"logical_time":1,"correlation_id":"a".repeat(32),"payload":{"kind":"speech","text":"I stopped after repeated rounds without confirmed progress"}}})).await.unwrap();
        let db = rusqlite::Connection::open(root_path.join("kernel.db")).unwrap();
        timeout(Duration::from_secs(3), async {
            while db.query_row("SELECT count(*) FROM presence_holds", [], |r| r.get::<_, i64>(0)).unwrap() != 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        // Includes the runtime's periodic tick: no unsolicited TTS or TurnDone.
        assert!(timeout(Duration::from_millis(5200), async {
            loop {
                match c.next().await.unwrap() {
                    Message::PresenceUpdate {..} => {},
                    other => panic!("background report must be silent: {other:?}"),
                }
            }
        }).await.is_err());
        for (turn, source, expect_audio) in [
            ("hermetic-voice", Source::Voice, true),
            ("hermetic-text", Source::Text, false),
        ] {
        conversation::write(&mut c.send, &Message::ConversationTurn {
            // Speech recognition is known to invent this prefix.
            text:if expect_audio { "ChatGPT, Show a card" } else { "Show a card" }.into(),
            turn_id:turn.into(), source, focus_seq:None
        }).await.unwrap();
        let call = socket::read(&mut computer).await.unwrap();
        assert_eq!(call["kind"], "tool_call");
        assert_eq!(call["capability"], "overlay.card");
        assert_eq!(call["arguments"], json!({"text":"Hello"}));
        socket::write(&mut computer, &json!({"kind":"tool_result","id":call["id"],"result":{"displayed":true,"card_id":"fixture-card"}})).await.unwrap();
        let mut audio = Vec::new();
        let mut seq_expected = 0;
        let mut final_audio_seen = false;
        let mut text_seen = false;
        loop {
            match c.next().await.unwrap() {
                Message::PresenceUpdate {..} => {},
                Message::SpeechAudio {turn_id, chunk, seq, pcm, final_audio, final_chunk} => {
                    assert!(expect_audio);
                    assert_eq!(turn_id, turn);
                    assert_eq!(chunk, 0);
                    assert_eq!(seq, seq_expected);
                    seq_expected += 1;
                    assert!(!final_audio_seen);
                    audio.extend(conversation::decode_base64(&pcm).unwrap());
                    final_audio_seen = final_audio;
                    if final_audio { assert!(final_chunk); }
                },
                Message::SpeechReply {turn_id, text, chunk, final_chunk} => {
                    assert!(!expect_audio);
                    assert!(!text_seen);
                    assert_eq!(turn_id, turn);
                    assert_eq!(text, "Displayed fixture-card.");
                    assert_eq!(chunk, 0);
                    assert!(final_chunk);
                    text_seen = true;
                },
                Message::TurnDone {turn_id} => {
                    assert_eq!(turn_id, turn);
                    break;
                },
                other => panic!("unexpected turn response {other:?}"),
            }
        }
        if turn == "hermetic-voice" {
            // Actual re-entry drains held updates silently; the next Computer
            // turn must still receive the same report from recent context.
            conversation::write(&mut c.send, &Message::ForegroundChanged {seq:1,app_bundle_id:"net.minecraft.client".into(),app_name:"Minecraft".into(),executable_name:"java".into(),process_tag:None}).await.unwrap();
            conversation::write(&mut c.send, &Message::ForegroundChanged {seq:2,app_bundle_id:"com.apple.finder".into(),app_name:"Finder".into(),executable_name:"Finder".into(),process_tag:None}).await.unwrap();
            loop {
                match c.next().await.unwrap() {
                    Message::PresenceUpdate {revision:_, active_app, ..} if active_app == "computer" => break,
                    Message::PresenceUpdate {..} => {},
                    other => panic!("re-entry must be silent: {other:?}"),
                }
            }
            assert_eq!(db.query_row("SELECT count(*) FROM presence_holds", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        }
        if expect_audio {
            assert!(seq_expected >= 3, "PCM must span multiple wire frames");
            assert!(final_audio_seen);
            assert_eq!(audio, expected_pcm);
        } else {
            assert!(text_seen);
            assert!(audio.is_empty());
        }
        }
        for (turn, text, cancel) in [
            ("failed", "Provider failure", false),
            ("cancelled", "Do not retain me", true),
            ("followup", "And it?", false),
        ] {
            conversation::write(&mut c.send, &Message::ConversationTurn {
                text:text.into(), turn_id:turn.into(), source:Source::Text, focus_seq:None
            }).await.unwrap();
            if cancel {
                tokio::time::sleep(Duration::from_millis(100)).await;
                conversation::write(&mut c.send, &Message::ConversationCancel { turn_id:turn.into() }).await.unwrap();
            }
            loop {
                match c.next().await.unwrap() {
                    Message::TurnDone {turn_id} | Message::ConversationError {turn_id} if turn_id == turn => break,
                    Message::SpeechReply {..} | Message::SpeechAudio {..} | Message::PresenceUpdate {..} => (),
                    other => panic!("unexpected follow-up response {other:?}"),
                }
            }
        }
        // Negotiate images explicitly: legacy text peers remain covered above.
        c.connection.close(0u32.into(), b"upgrade");
        let addr = iroh::EndpointAddr::from_parts(hub, ready["direct_addresses"].as_array().unwrap().iter().map(|v| iroh::TransportAddr::Ip(v.as_str().unwrap().parse().unwrap())));
        let mut c = Conversation::connect_offering(&device, addr, &conversation::OFFER_V8).await.unwrap();
        conversation::write(&mut c.send, &Message::ReplyMode { audio: false }).await.unwrap();
        conversation::write(&mut c.send, &Message::ConversationImageTurn {
            text: "What color is this screenshot?".into(), turn_id: "picture-fixture".into(),
            image: conversation::ConversationImage { mime: "image/png".into(), data: "iVBORw0KGgo=".into() },
        }).await.unwrap();
        for turn in ["picture-fixture", "after-picture"] {
            if turn == "after-picture" {
                conversation::write(&mut c.send, &Message::ConversationTurn {
                    text: "And the picture?".into(), turn_id: turn.into(), source: Source::Text, focus_seq: None,
                }).await.unwrap();
            }
            let mut answered = false;
            loop {
                match c.next().await.unwrap() {
                    Message::SpeechReply { text, .. } => { assert_eq!(text, "Picture fixture answered."); answered = true; },
                    Message::TurnDone { turn_id } if turn_id == turn => { assert!(answered); break; },
                    Message::PresenceUpdate { .. } => {},
                    other => panic!("unexpected image reply {other:?}"),
                }
            }
        }
        llm_task.await.unwrap();
        tts_task.await.unwrap();
        c.connection.close(0u32.into(), b"done");
        drop(computer);
        device.close().await;
        drop(child);
    }).await.expect("hermetic serve turn timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_cleaner_is_contextual_bounded_and_text_bypasses_it() {
    timeout(Duration::from_secs(45), async {
        let llm = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tts = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let llm_endpoint = format!("http://{}/v1/chat/completions", llm.local_addr().unwrap());
        let tts_endpoint = format!("http://{}/v1/audio/speech", tts.local_addr().unwrap());
        let llm_task = tokio::spawn(async move {
            for step in 0..5 {
                let (mut stream, req) = request(&llm, "/v1/chat/completions").await;
                assert_eq!(req["model"], "gpt-5.4-mini");
                let data: Value = serde_json::from_str(req["messages"][1]["content"].as_str().unwrap()).unwrap();
                let ctx: Value = serde_json::from_str(data["context"].as_str().unwrap()).unwrap();
                assert_eq!(ctx["app_name"], "Minecraft");
                assert!(ctx["domain_terms"].as_array().unwrap().contains(&json!("tree")));
                assert_eq!(ctx["entities"], json!(["Pip"]));
                if step == 1 {
                    let turns = ctx["recent_turns"].as_array().unwrap();
                    assert!(turns.iter().any(|t| t.as_str().unwrap().contains("Clear this tree")));
                    assert!(turns.iter().any(|t| t.as_str().unwrap().contains("Tree cleared")));
                    assert!(turns.iter().any(|t| t.as_str().unwrap().contains("Oak ready")));
                }
                if step == 2 {
                    stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                } else if step == 4 {
                    tokio::time::sleep(Duration::from_millis(2400)).await;
                    // Client must have failed open without waiting for this body.
                } else {
                    let cleaned = if step == 3 { "x".repeat(4097) } else { "Clear this tree".into() };
                    let output = json!({"cleaned":cleaned});
                    response(stream, "application/json", json!({"choices":[{"finish_reason":"stop","message":{"content":output.to_string()}}]}).to_string().as_bytes()).await;
                }
            }
            // No Stage-2 request may be made for the final typed turn.
            assert!(timeout(Duration::from_millis(300), llm.accept()).await.is_err());
        });
        let tts_task = tokio::spawn(async move {
            for _ in 0..7 {
                let (mut stream, _) = request(&tts, "/v1/audio/speech").await;
                stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            }
        });
        let device = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()).unwrap()
            .bind().await.unwrap();
        // Relative paths avoid Unix socket length limits in deep worktrees.
        let root = tempfile::Builder::new().prefix("hermetic-").tempdir_in(".").unwrap();
        let root_path = std::path::Path::new(root.path().file_name().unwrap());
        let config = root_path.join("config.json");
        std::fs::write(&config, json!({
            "bind_loopback":true,
            "peers": [{"device": device.id().to_string(), "grants": []}],
            "app_presence":{
                "paired_device":device.id().to_string(),
                "face_coglet":format!("coglet:{}", SecretKey::generate().public()),
                "cleaner_model":"gpt-5.4-mini", "model":"hermetic-planner", "tts_endpoint":tts_endpoint, "llm_endpoint":llm_endpoint
            }
        }).to_string()).unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        use std::os::{fd::AsRawFd, unix::process::CommandExt};
        let (mut producer, consumer) = std::os::unix::net::UnixStream::pair().unwrap();
        std::io::Write::write_all(&mut producer, b"hermetic-fixture-key").unwrap();
        drop(producer);
        let inherited = consumer.as_raw_fd();
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_coglet-hub"));
        cmd.args(["serve", root_path.to_str().unwrap(), config.to_str().unwrap(), "--secret-fd", "198"])
            // Empty private PATH prevents consulting the host's real token broker;
            // this test must use only the explicitly inherited fixture secret.
            .env("PATH", root_path)
            .env_remove("OPENAI_API_KEY")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit());
        // SAFETY: only async-signal-safe dup2 is called before exec; the parent
        // owns consumer until spawn returns. 198 is private to the child.
        unsafe { cmd.pre_exec(move || {
            if libc::dup2(inherited, 198) < 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        }); }
        let mut child = Child(cmd.spawn().unwrap());
        drop(consumer);
        let stdout = child.0.stdout.take().unwrap();
        let ready: Value = tokio::task::spawn_blocking(move || {
            use std::io::BufRead;
            let line = std::io::BufReader::new(stdout).lines().next().expect("serve exited before ready").unwrap();
            serde_json::from_str(&line).unwrap()
        }).await.unwrap();
        assert!(
            ready["invites"][device.id().to_string()].as_str().is_some_and(|invite| !invite.is_empty()),
            "serve must emit the paired device bootstrap invite"
        );
        let hub = ready["hub"].as_str().unwrap().parse().unwrap();
        let addr = iroh::EndpointAddr::from_parts(hub, ready["direct_addresses"].as_array().unwrap().iter().map(|v| iroh::TransportAddr::Ip(v.as_str().unwrap().parse().unwrap())));

        let mut minecraft = UnixStream::connect(root_path.join("domains.sock")).await.unwrap();
        socket::write(&mut minecraft, &json!({"kind":"register","domain":"minecraft","device":ready["hub"],
            "match_rules":[{"app_bundle_id":"net.minecraft.client"}]})).await.unwrap();
        assert_eq!(socket::read(&mut minecraft).await.unwrap()["kind"], "registered");
        let mut c = Conversation::connect_offering(&device, addr, &[VERSION_V3]).await.unwrap();
        conversation::write(&mut c.send, &Message::ForegroundChanged {seq:1, app_bundle_id:"net.minecraft.client".into(), app_name:"Minecraft".into(), executable_name:"java".into(), process_tag:None}).await.unwrap();
        conversation::write(&mut c.send, &Message::ForegroundChanged {seq:2, app_bundle_id:"com.softmax.app".into(), app_name:"Softmax".into(), executable_name:"Softmax".into(), process_tag:None}).await.unwrap();
        for step in 0..6 {
            let turn = format!("clean-{step}");
            let source = if step == 5 { Source::Text } else { Source::Voice };
            let start = std::time::Instant::now();
            conversation::write(&mut c.send, &Message::ConversationTurn {text:"Clear history".into(),turn_id:turn.clone(),source,focus_seq:Some(2)}).await.unwrap();
            let call = timeout(Duration::from_secs(3), async {
                loop {
                    let frame = socket::read(&mut minecraft).await.unwrap();
                    if frame["kind"] == "conversation_turn" { break frame; }
                }
            }).await.unwrap();
            assert_eq!(call["text"], if step < 2 {"Clear this tree"} else {"Clear history"});
            assert!(call["text"].as_str().unwrap().len() <= 4096);
            if step == 4 {
                assert!(start.elapsed() < Duration::from_millis(2200));
            }
            socket::write(&mut minecraft, &json!({"kind":"speech","id":call["id"],"text":"Tree cleared","final_chunk":true})).await.unwrap();
            socket::write(&mut minecraft, &json!({"kind":"done","id":call["id"]})).await.unwrap();
            loop { if matches!(c.next().await.unwrap(), Message::TurnDone {turn_id} if turn_id == turn) {break;} }
            if step == 0 {
                socket::write(&mut minecraft, &json!({"kind":"proactive","event":{"kind":"minecraft.update","seq":1,"logical_time":1,"correlation_id":"a".repeat(32),"payload":{"kind":"speech","text":"Oak ready"}}})).await.unwrap();
                loop { if matches!(c.next().await.unwrap(), Message::TurnDone {..}) {break;} }
            }
        }
        llm_task.await.unwrap();
        tts_task.await.unwrap();
        c.connection.close(0u32.into(), b"done");
        device.close().await;
        drop(child);
    }).await.expect("Stage-2 fixture timed out");
}
