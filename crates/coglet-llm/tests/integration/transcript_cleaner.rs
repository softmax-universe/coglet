use coglet_llm::{realtime_token::transcription_session_update, transcript_cleaner::*};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
fn multi_word_guidance_and_context_are_sent_with_cloned_client() {
    // Transport regression, not a live model-quality oracle.
    for (app, expected) in [
        ("Minecraft", "clear this tree"),
        ("Safari", "clear history"),
        ("", "clear history"),
    ] {
        let (cfg, rx, server) = fake(200, receipt(expected).to_string(), Duration::ZERO, false);
        let context = VoiceContext {
            app_name: app.into(),
            domain_terms: vec!["tree".into(), "clear".into()],
            ..Default::default()
        };
        let clone = cfg.clone();
        let result = clean_transcript("clear history", &context, &clone);
        assert_eq!(result.cleaned, expected);
        assert!(!result.fallback);
        let sent = rx.recv().unwrap();
        let instructions = sent["messages"][0]["content"].as_str().unwrap();
        assert!(instructions.contains("multi-word"));
        assert!(instructions.contains("Browser/Safari"));
        assert!(instructions.contains("'clear history' ->"));
        let data: Value =
            serde_json::from_str(sent["messages"][1]["content"].as_str().unwrap()).unwrap();
        let hints: Value = serde_json::from_str(data["context"].as_str().unwrap()).unwrap();
        assert_eq!(hints["app_name"], app);
        server.join().unwrap();
    }
}
fn context() -> VoiceContext {
    VoiceContext {
        app_name: "Workshop".into(),
        active_goal: "Prepare a parts order".into(),
        recent_turns: vec!["We need a bronze gear".into()],
        entities: vec!["bronze gear".into()],
        domain_terms: vec!["lathe".into()],
    }
}

fn receipt(cleaned: &str) -> Value {
    json!({"choices":[{"finish_reason":"stop", "message":{"content":json!({"cleaned":cleaned}).to_string()}}]})
}

// Transport/codec fixture, NOT a model-quality oracle. Captures actual wire data.
fn fake(
    status: u16,
    body: String,
    delay: Duration,
    stall_body: bool,
) -> (CleanerConfig, mpsc::Receiver<Value>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/clean", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut size = 0;
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                size = n.trim().parse().unwrap();
            }
            headers.push_str(&line);
        }
        assert!(headers.contains("authorization: Bearer fixture-secret"));
        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes).unwrap();
        tx.send(serde_json::from_slice(&bytes).unwrap()).unwrap();
        if !stall_body {
            thread::sleep(delay);
        }
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.flush();
        if stall_body {
            thread::sleep(delay);
        }
        let _ = stream.write_all(body.as_bytes());
    });
    let mut config = CleanerConfig::default();
    config.endpoint = url;
    let config = config
        .with_secret(&mut |_: &str| Ok("fixture-secret".to_owned()), "fixture")
        .unwrap();
    (config, rx, handle)
}

#[test]
fn bounded_context_preserves_valid_json_unicode_and_latest_turns() {
    let mut ctx = context();
    ctx.recent_turns = (0..10).map(|i| format!("turn {i}")).collect();
    let p: Value = serde_json::from_str(&ctx.prompt()).unwrap();
    assert_eq!(
        p["recent_turns"],
        json!(["turn 6", "turn 7", "turn 8", "turn 9"])
    );
    assert_eq!(p["entities"][0], "bronze gear");
    for text in ["🍊\"\\\n".repeat(4096), "\u{0000}".repeat(30_000)] {
        ctx.app_name = text.clone();
        ctx.active_goal = text.clone();
        ctx.recent_turns = vec![text.clone(); 100];
        ctx.entities = vec![text.clone(); 100];
        ctx.domain_terms = vec![text; 100];
        let prompt = ctx.prompt();
        assert!(prompt.len() <= MAX_CONTEXT_BYTES);
        let parsed: Value = serde_json::from_str(&prompt).unwrap();
        assert!(parsed.is_object());
    }
}

#[test]
fn realtime_ga_update_is_dynamic_and_has_no_speech_generation() {
    let mut ctx = context();
    let first = transcription_session_update(&ctx, Some("en")).unwrap();
    assert_eq!(first["type"], "session.update");
    assert_eq!(first["session"]["type"], "transcription");
    let input = &first["session"]["audio"]["input"];
    assert_eq!(input["transcription"]["model"], "gpt-4o-transcribe");
    assert_eq!(input["transcription"]["language"], "en");
    assert_eq!(input["turn_detection"]["type"], "server_vad");
    assert_eq!(input["format"], json!({"type":"audio/pcm","rate":24000}));
    ctx.entities = vec!["Pip".into(), "Dot".into()];
    let second = transcription_session_update(&ctx, None).unwrap();
    assert_ne!(
        input["transcription"]["prompt"],
        second["session"]["audio"]["input"]["transcription"]["prompt"]
    );
    assert!(
        second["session"]["audio"]["input"]["transcription"]
            .get("language")
            .is_none()
    );
    for language in ["", "eng", "EN", "é"] {
        assert!(transcription_session_update(&ctx, Some(language)).is_err());
    }
}

#[test]
fn asr_hints_are_only_bounded_names_not_context_or_json() {
    let mut ctx = context();
    ctx.entities = vec!["Pip".into(), "Dot".into()];
    assert_eq!(ctx.asr_prompt(), "Pip, Dot.");
    let update = transcription_session_update(&ctx, None).unwrap();
    let prompt = update["session"]["audio"]["input"]["transcription"]["prompt"]
        .as_str()
        .unwrap();
    for forbidden in [
        "active_goal",
        "recent_turns",
        "Workshop",
        "Prepare",
        "bronze",
        "lathe",
        "{",
        "}",
    ] {
        assert!(!prompt.contains(forbidden));
    }
    ctx.active_goal = "Different goal".into();
    ctx.recent_turns = vec!["Different turn".into()];
    assert_eq!(ctx.asr_prompt(), prompt);
    for names in [
        vec!["É".repeat(40), "東京".into(), "Dot".into()],
        vec!["A".repeat(63), "Pip".into()],
        vec!["Pip".into(); 100],
        vec![
            "{\"active_goal\":\"x\"}".into(),
            "Do this command now".into(),
            "lowercase".into(),
        ],
    ] {
        ctx.entities = names;
        let hints = ctx.asr_prompt();
        assert!(hints.len() <= 64);
        assert!(hints.chars().count() <= 64);
        assert!(!hints.contains('{'));
    }
    ctx.entities.clear();
    let update = transcription_session_update(&ctx, None).unwrap();
    assert!(
        update["session"]["audio"]["input"]["transcription"]
            .get("prompt")
            .is_none()
    );
}

#[test]
fn hallucinated_chatgpt_prefix_is_removed_with_and_without_stage_two() {
    for raw in ["ChatGPT, send it", " chatgpt,  send it"] {
        let result = clean_transcript(raw, &context(), &CleanerConfig::default());
        assert_eq!(result.raw, raw);
        assert_eq!(result.cleaned, "send it");
        assert!(result.changed && result.fallback);
    }
    for raw in ["Ask ChatGPT, please", "ChatGPT is a name", "チャット"] {
        assert_eq!(
            clean_transcript(raw, &context(), &CleanerConfig::default()).cleaned,
            raw
        );
    }
    let (config, rx, handle) = fake(
        200,
        receipt("ChatGPT, send it").to_string(),
        Duration::ZERO,
        false,
    );
    let result = clean_transcript("ChatGPT, send it", &context(), &config);
    assert_eq!(result.cleaned, "send it");
    let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let data: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(data["raw"], "send it");
    assert_eq!(data["context"], context().prompt());
    handle.join().unwrap();
}

#[test]
fn wire_contract_for_filler_stutter_backtrack_and_homophone_cases() {
    // These expected replies test round-trip plumbing and policy delivery only.
    // The ignored live regression below is the actual model-quality test.
    for (raw, expected) in [
        ("um uh order order the gear, you know", "order the gear"),
        ("order five, actually make it six", "order six"),
        (
            "order five, wait no, six bronze gears",
            "order six bronze gears",
        ),
        ("order a bronze dear", "order a bronze gear"),
        ("I like blue", "I like blue"),
    ] {
        let (config, rx, handle) = fake(200, receipt(expected).to_string(), Duration::ZERO, false);
        let result = clean_transcript(raw, &context(), &config);
        assert!(!result.fallback);
        assert_eq!(result.raw, raw);
        assert_eq!(result.cleaned, expected);
        assert_eq!(result.changed, raw != expected);
        let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(request["model"], "gpt-5.4-mini");
        assert_eq!(request["temperature"], 0);
        assert_eq!(request["messages"][0]["content"], CLEANER_INSTRUCTIONS);
        let data: Value =
            serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(data["raw"], raw);
        assert_eq!(data["context"], context().prompt());
        handle.join().unwrap();
    }
}

#[test]
fn gpt_5_cleaner_models_disable_reasoning_and_others_omit_it() {
    for (model, expected) in [
        ("gpt-5.4-mini", Some("none")),
        ("gpt-5.4-nano", Some("none")),
        ("openai/gpt-5.4-mini", Some("none")),
        ("gpt-4o-mini", None),
    ] {
        let (mut config, rx, handle) = fake(
            200,
            receipt("order six").to_string(),
            Duration::ZERO,
            false,
        );
        config.model = model.into();
        let result = clean_transcript("order six", &context(), &config);
        assert!(!result.fallback);
        let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(request["model"], model);
        assert_eq!(request.get("reasoning_effort").and_then(Value::as_str), expected);
        handle.join().unwrap();
    }
}

#[test]
fn timeout_is_fail_open_for_headers_and_body_without_retry() {
    for stall_body in [false, true] {
        let (mut config, rx, handle) = fake(
            200,
            receipt("changed").to_string(),
            Duration::from_millis(300),
            stall_body,
        );
        config.timeout = Duration::from_millis(50);
        let start = Instant::now();
        let result = clean_transcript("um raw", &context(), &config);
        assert!(result.fallback);
        assert!(!result.changed);
        assert_eq!(result.cleaned, "um raw");
        assert!(
            start.elapsed() < Duration::from_millis(250),
            "deadline did not bound HTTP reading"
        );
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
    }
}

#[test]
fn errors_invalid_and_truncated_receipts_preserve_raw() {
    for (status, body) in [
        (429, receipt("no").to_string()), (500, "provider details".into()),
        (302, String::new()), (200, "not json".into()),
        (200, json!({"choices":[]}).to_string()),
        (200, json!({"choices":[{"finish_reason":"length", "message":{"content":"{\"cleaned\":\"partial\"}"}}]}).to_string()),
        (200, receipt("").to_string()), (200, receipt(&"x".repeat(MAX_TRANSCRIPT_BYTES+1)).to_string()),
        (200, "x".repeat(65_537)),
        (200, json!({"choices":[{"finish_reason":"stop","message":{"content":"{\"cleaned\":\"x\",\"extra\":1}"}}]}).to_string()),
    ] {
        let (config, rx, handle) = fake(status, body, Duration::ZERO, false);
        let result = clean_transcript("original", &context(), &config);
        assert!(result.fallback); assert!(!result.changed); assert_eq!(result.cleaned, "original");
        rx.recv_timeout(Duration::from_secs(2)).unwrap(); handle.join().unwrap();
    }
}

#[test]
fn default_disabled_empty_oversized_zero_budget_and_endpoint_changes_fail_open() {
    let config = CleanerConfig::default();
    assert_eq!(config.timeout, Duration::from_millis(1500));
    assert!(clean_transcript("raw", &context(), &config).fallback);
    for endpoint in [
        "http://example.com/",
        "https://user:pass@example.com/",
        "https://example.com/?key=x",
        "file:///tmp/key",
    ] {
        let mut config = CleanerConfig::default();
        config.endpoint = endpoint.into();
        assert!(
            config
                .with_secret(
                    &mut |_: &str| -> coglet_llm::Result<String> {
                        panic!("must not resolve secret")
                    },
                    "unused"
                )
                .is_err()
        );
    }
    let mut config = CleanerConfig::default();
    config.timeout = Duration::ZERO;
    for raw in ["".to_owned(), "x".repeat(MAX_TRANSCRIPT_BYTES + 1)] {
        let result = clean_transcript(&raw, &context(), &config);
        assert!(result.fallback);
        assert_eq!(result.cleaned, raw);
    }
}

/// Explicitly opted-in, potentially billable model-quality regression. CI never
/// executes this. Supply authorized CLEANER_TEST_KEY/ENDPOINT/MODEL together.
#[test]
#[ignore = "requires explicitly authorized live provider and model"]
fn live_cleanup_regressions() {
    let mut config = CleanerConfig::default();
    config.endpoint = std::env::var("CLEANER_TEST_ENDPOINT").expect("explicit endpoint");
    config.model = std::env::var("CLEANER_TEST_MODEL").expect("explicit non-reasoning model");
    config.timeout = Duration::from_millis(
        std::env::var("CLEANER_TEST_TIMEOUT_MS")
            .unwrap_or("1500".into())
            .parse()
            .unwrap(),
    );
    let config = config
        .with_secret(
            &mut |_: &str| std::env::var("CLEANER_TEST_KEY").map_err(|_| "missing test key".into()),
            "live",
        )
        .unwrap();
    for (raw, expected) in [
        ("um uh order order the gear, you know", "order the gear"),
        ("order five, actually make it six", "order six"),
        (
            "order five, wait no, six bronze gears",
            "order six bronze gears",
        ),
        ("order a bronze dear", "order a bronze gear"),
        ("I like blue", "I like blue"),
    ] {
        let result = clean_transcript(raw, &context(), &config);
        assert!(
            !result.fallback,
            "live request fell back after {}ms",
            result.cleaner_ms
        );
        assert_eq!(
            result.cleaned.trim().trim_end_matches('.').to_lowercase(),
            expected.to_lowercase()
        );
    }
}
