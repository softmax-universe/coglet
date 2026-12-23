use coglet_llm::realtime_token::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

const NOW: u64 = 1_796_108_000;

/// One-shot loopback provider: captures (headers, body) and replies with `reply`.
fn fake(status: u16, reply: Value) -> (String, mpsc::Receiver<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/mint",
        listener.local_addr().unwrap().port()
    );
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        let mut len = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
            head.push_str(&line);
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        tx.send((head, serde_json::from_slice(&body).unwrap()))
            .unwrap();
        let text = reply.to_string();
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
            text.len()
        )
        .unwrap();
    });
    (url, rx)
}

fn config(provider: RealtimeProvider, endpoint: String) -> RealtimeTokenConfig {
    RealtimeTokenConfig {
        provider,
        endpoint,
        model: match provider {
            RealtimeProvider::OpenAiRealtime => "gpt-realtime".into(),
            RealtimeProvider::GeminiLive => "gemini-live-2.5-flash-preview".into(),
        },
        voice: Some("marin".into()),
        secret_name: "openai".into(),
        ttl: Duration::from_secs(300),
        timeout: Duration::from_secs(5),
    }
}

#[test]
fn openai_mint_uses_secret_store_and_never_leaks_key() {
    let (url, rx) = fake(
        200,
        json!({"value": "ek_abc123", "expires_at": NOW + 120, "session": {}}),
    );
    let secrets = |name: &str| -> coglet_llm::Result<String> {
        assert_eq!(name, "openai");
        Ok("sk-real-provider-key".into())
    };
    let mut minter =
        RealtimeTokenMinter::new(config(RealtimeProvider::OpenAiRealtime, url), secrets).unwrap();
    let token = minter.mint(NOW).unwrap();
    let (head, body) = rx.recv().unwrap();
    assert!(head.contains("authorization: Bearer sk-real-provider-key"));
    assert_eq!(body["expires_after"]["seconds"], 300);
    assert_eq!(body["session"]["model"], "gpt-realtime");
    assert_eq!(body["session"]["audio"]["output"]["voice"], "marin");
    assert_eq!(token.route, "openai_realtime");
    assert_eq!(token.value, "ek_abc123");
    assert_eq!(token.expires_at_unix, NOW + 120);
    let wire = token.to_json().to_string();
    assert!(!wire.contains("sk-real-provider-key"));
    assert!(!format!("{token:?}").contains("ek_abc123"));
}

#[test]
fn transcription_mint_keeps_key_in_host_and_uses_transcription_intent() {
    use coglet_llm::transcript_cleaner::VoiceContext;
    let (url, rx) = fake(200, json!({"value": "ek_asr", "expires_at": NOW + 60}));
    let mut cfg = config(RealtimeProvider::OpenAiRealtime, url);
    cfg.model = "gpt-4o-mini-transcribe".into();
    let context = VoiceContext {
        active_goal: "must not leak goal".into(),
        recent_turns: vec!["must not leak turns".into()],
        entities: vec!["Pip".into(), "Dot".into()],
        ..Default::default()
    };
    let mut minter = RealtimeTokenMinter::new_transcription(
        cfg,
        |_: &str| Ok("fixture-secret".into()),
        &context,
        Some("en"),
        true,
    )
    .unwrap();
    let token = minter
        .mint_with_secret(|_, name| {
            assert_eq!(name, "openai");
            Ok(("fixture-secret".into(), NOW))
        })
        .unwrap();
    let (headers, body) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(headers.contains(&format!("authorization: Bearer {}", "fixture-secret")));
    assert_eq!(body["session"]["type"], "transcription");
    assert!(body["session"].get("model").is_none());
    assert!(body["session"]["audio"].get("output").is_none());
    let input = &body["session"]["audio"]["input"];
    assert_eq!(
        input["transcription"],
        json!({"model":"gpt-4o-mini-transcribe", "language":"en", "prompt":"Pip, Dot."})
    );
    assert!(input["turn_detection"].is_null());
    assert_eq!(body["expires_after"]["seconds"], 300);
    assert!(!body.to_string().contains("must not leak"));
    assert_eq!(
        token.connect_url,
        "wss://api.openai.com/v1/realtime?intent=transcription"
    );
    assert_eq!(token.model, "gpt-4o-mini-transcribe");
    assert_eq!(token.expires_at_unix, NOW + 60);
    assert!(!token.to_json().to_string().contains("fixture-secret"));

    let cfg = config(RealtimeProvider::GeminiLive, "https://example.com".into());
    let minter = RealtimeTokenMinter::new_transcription(
        cfg,
        |_: &str| Ok("k".into()),
        &context,
        Some("en"),
        true,
    )
    .unwrap();
    let body = minter.request_body(NOW);
    assert_eq!(body["uses"], 1);
    assert_eq!(body["expireTime"], rfc3339(NOW + 300));
    assert_eq!(body["newSessionExpireTime"], body["expireTime"]);
    assert_eq!(
        body["bidiGenerateContentSetup"]["generationConfig"]["responseModalities"],
        json!(["TEXT"])
    );
    assert_eq!(
        body["bidiGenerateContentSetup"]["realtimeInputConfig"]["automaticActivityDetection"]["disabled"],
        true
    );
    assert_eq!(
        body["bidiGenerateContentSetup"]["inputAudioTranscription"],
        json!({"mode":"VERBATIM", "languageCodes":["en"]})
    );
    assert!(!body.to_string().contains("must not leak"));
    for provider in [
        RealtimeProvider::OpenAiRealtime,
        RealtimeProvider::GeminiLive,
    ] {
        for language in [
            "", "EN", "eng", "é", "e1", "en-", "en-us", "en-US-x", "é-US",
        ] {
            assert!(
                RealtimeTokenMinter::new_transcription(
                    config(provider, "https://example.com".into()),
                    |_: &str| Ok("k".into()),
                    &context,
                    Some(language),
                    true
                )
                .is_err()
            );
        }
    }
    for version in ["v1alpha", "v1beta"] {
        let cfg = config(
            RealtimeProvider::GeminiLive,
            format!("https://generativelanguage.googleapis.com/{version}/auth_tokens"),
        );
        let token = parse_receipt(&cfg, &json!({"name":"auth_tokens/fixture"}), NOW).unwrap();
        assert!(token.connect_url.contains(&format!(".{version}.")));
        assert!(!format!("{token:?}").contains("auth_tokens/fixture"));
    }
    let cfg = config(
        RealtimeProvider::OpenAiRealtime,
        "https://example.com".into(),
    );
    let minter = RealtimeTokenMinter::new_transcription(
        cfg,
        |_: &str| Ok("k".into()),
        &context,
        None,
        false,
    )
    .unwrap();
    assert_eq!(
        minter.request_body(NOW)["session"]["audio"]["input"]["turn_detection"]["type"],
        "server_vad"
    );
}

#[test]
fn gemini_mint_requests_single_use_constrained_token() {
    let (url, rx) = fake(200, json!({"name": "auth_tokens/xyz"}));
    let secrets = |_: &str| -> coglet_llm::Result<String> { Ok("AIza-real".into()) };
    let mut minter =
        RealtimeTokenMinter::new(config(RealtimeProvider::GeminiLive, url), secrets).unwrap();
    let token = minter.mint(NOW).unwrap();
    let (head, body) = rx.recv().unwrap();
    assert!(head.contains("x-goog-api-key: AIza-real"));
    assert_eq!(body["uses"], 1);
    assert_eq!(body["expireTime"], rfc3339(NOW + 300));
    assert_eq!(
        body["bidiGenerateContentSetup"]["model"],
        "models/gemini-live-2.5-flash-preview"
    );
    assert_eq!(token.route, "gemini_live");
    assert_eq!(token.value, "auth_tokens/xyz");
    assert!(
        token
            .connect_url
            .ends_with("BidiGenerateContentConstrained")
    );
}

#[test]
fn provider_expiry_is_clamped_and_rejections_are_typed() {
    let cfg = config(
        RealtimeProvider::OpenAiRealtime,
        "https://api.openai.com/v1/realtime/client_secrets".into(),
    );
    let long = parse_receipt(
        &cfg,
        &json!({"value": "ek_1", "expires_at": NOW + 99_999}),
        NOW,
    )
    .unwrap();
    assert_eq!(long.expires_at_unix, NOW + 300);
    assert!(parse_receipt(&cfg, &json!({"value": "ek_1", "expires_at": NOW}), NOW).is_err());
    assert!(parse_receipt(&cfg, &json!({"value": ""}), NOW).is_err());
    let beta = parse_receipt(
        &cfg,
        &json!({"client_secret": {"value": "ek_2", "expires_at": NOW + 60}}),
        NOW,
    )
    .unwrap();
    assert_eq!(beta.value, "ek_2");

    let (url, _rx) = fake(401, json!({"error": "bad key"}));
    let ok = |_: &str| -> coglet_llm::Result<String> { Ok("k".into()) };
    let err = RealtimeTokenMinter::new(config(RealtimeProvider::OpenAiRealtime, url), ok)
        .unwrap()
        .mint(NOW)
        .unwrap_err();
    assert!(err.contains("permission_denied"));

    let missing = |_: &str| -> coglet_llm::Result<String> { Err("nope".into()) };
    let err = RealtimeTokenMinter::new(cfg, missing)
        .unwrap()
        .mint(NOW)
        .unwrap_err();
    assert_eq!(err, "realtime provider secret unavailable");
}

#[test]
fn unsafe_policy_is_refused() {
    let ok = |_: &str| -> coglet_llm::Result<String> { Ok("k".into()) };
    for (endpoint, ttl) in [
        ("http://example.com/mint", 300),
        ("https://user@api.openai.com/x", 300),
        ("https://api.openai.com/x?key=1", 300),
        ("https://api.openai.com/x", 3600),
        ("https://api.openai.com/x", 1),
    ] {
        let mut cfg = config(RealtimeProvider::OpenAiRealtime, endpoint.into());
        cfg.ttl = Duration::from_secs(ttl);
        assert!(
            RealtimeTokenMinter::new(cfg, ok).is_err(),
            "{endpoint} {ttl}"
        );
    }
}

#[test]
fn routes_and_rfc3339() {
    assert_eq!(
        RealtimeProvider::from_route("gemini_live"),
        Some(RealtimeProvider::GeminiLive)
    );
    assert_eq!(RealtimeProvider::from_route("local_mac"), None);
    assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(rfc3339(1_796_108_000), "2026-12-01T06:53:20Z");
}
