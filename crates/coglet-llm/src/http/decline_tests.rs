use super::*;
use std::{cell::Cell, io::Write, net::TcpListener};

const PRIVATE: &str = "private-decline https://provider.invalid/billing/key-settings";
const SUCCESS: &str = r#"{"choices":[{"message":{"content":"hello"}}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;

fn config(listener: &TcpListener, api: Api) -> HttpConfig {
    HttpConfig {
        api,
        endpoint: format!("http://{}/complete", listener.local_addr().unwrap()),
        model: "fixture-model".into(),
        secret_name: "fixture-secret".into(),
        max_output_tokens: 10,
        max_prompt_bytes: 100,
        input_micro_per_token: 1,
        output_micro_per_token: 2,
        timeout: Duration::from_secs(2),
        chat: Default::default(),
    }
}
fn call(n: u8) -> Call {
    Call {
        coglet: format!("coglet:{}", "a".repeat(64)),
        request: json!({"id":format!("{n:032x}"),"input":{"prompt":"hi"}}),
        provider: "fixture".into(),
        ceiling: 1144,
    }
}
// Return the listening socket so the owning test can directly prove no second
// connection was attempted; no sleeps, wall-clock cooldowns or detached servers.
fn serve(
    listener: TcpListener,
    status: u16,
    body: &'static str,
) -> std::thread::JoinHandle<TcpListener> {
    listener.set_nonblocking(false).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut raw = Vec::new();
        loop {
            let mut buf = [0; 1024];
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&raw[..pos]);
                let len: usize = headers
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|s| s.parse().unwrap())
                    })
                    .unwrap();
                if raw.len() >= pos + 4 + len {
                    break;
                }
            }
        }
        write!(
            stream,
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        listener
    })
}
fn no_connection(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().err().unwrap().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
fn unavailable(result: Completion, id: &str) {
    assert_eq!(result.cost, 0);
    assert_eq!(result.reply["request_id"], id);
    assert_eq!(result.reply["error"]["code"], "unavailable");
    let text = result.reply.to_string();
    for private in [
        "private-decline",
        "https://",
        "billing",
        "key-settings",
        "fixture-key",
    ] {
        assert!(!text.contains(private));
    }
}

#[test]
fn declines_suppress_distinct_calls_until_exact_expiry_without_extending_or_caching_keys() {
    for api in [Api::OpenAi, Api::Anthropic] {
        for status in [401, 402] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let lookups = Cell::new(0);
            let mut provider = HttpProvider::new(config(&listener, api), |_: &str| {
                lookups.set(lookups.get() + 1);
                Ok(format!("fixture-key-{}", lookups.get()))
            })
            .unwrap();
            let start = Instant::now();
            let join = serve(listener, status, PRIVATE);
            let first = provider.complete_with_clock(&call(1), || Ok(()), || start);
            if status == 401 {
                let first = first.unwrap();
                assert_eq!(first.cost, 0);
                assert_eq!(first.reply["error"]["code"], "permission_denied");
                assert!(!first.reply.to_string().contains(PRIVATE));
            } else {
                assert_eq!(first.err().unwrap(), "uncertain provider response");
            }
            let listener = join.join().unwrap();
            let auth = Cell::new(0);
            for (n, elapsed) in [(2, 0), (3, 90), (4, 179)] {
                unavailable(
                    provider
                        .complete_with_clock(
                            &call(n),
                            || {
                                auth.set(auth.get() + 1);
                                Ok(())
                            },
                            || start + Duration::from_secs(elapsed),
                        )
                        .unwrap(),
                    &format!("{n:032x}"),
                );
                assert_eq!(lookups.get(), 1);
                no_connection(&listener);
            }
            assert_eq!(auth.get(), 3);
            assert!(provider.take_timings().is_none());
            // Authorization and input/ceiling validation win over suppression.
            assert_eq!(
                provider
                    .complete_with_clock(&call(5), || Err(PRIVATE.into()), || start)
                    .err()
                    .unwrap(),
                "permission_denied"
            );
            let mut invalid = call(6);
            invalid.request["input"] = json!({"prompt":"hi", "unexpected":true});
            assert_eq!(
                provider
                    .complete_with_clock(&invalid, || Ok(()), || start)
                    .unwrap()
                    .reply["error"]["code"],
                "invalid_argument"
            );
            invalid = call(7);
            invalid.ceiling = 0;
            assert_eq!(
                provider
                    .complete_with_clock(&invalid, || Ok(()), || start)
                    .unwrap()
                    .reply["error"]["code"],
                "resource_exhausted"
            );
            assert_eq!(lookups.get(), 1);
            no_connection(&listener);
            // The original deadline, not the last suppressed call's time, admits
            // a NEW request, fetching a fresh key. No original unknown is resent.
            let body = match api {
                Api::OpenAi | Api::OpenRouter => SUCCESS,
                Api::Anthropic => {
                    r#"{"content":[{"type":"text","text":"hello"}],"usage":{"input_tokens":3,"output_tokens":2}}"#
                }
                Api::Gemini => {
                    r#"{"candidates":[{"content":{"parts":[{"text":"hello"}]}}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":2}}"#
                }
            };
            let join = serve(listener, 200, body);
            let done = provider
                .complete_with_clock(&call(8), || Ok(()), || start + DECLINE_COOLDOWN)
                .unwrap();
            assert_eq!(done.cost, 7);
            assert_eq!(done.reply["status"], "succeeded");
            assert_eq!(lookups.get(), 2);
            let listener = join.join().unwrap();
            no_connection(&listener);
        }
    }
}

#[test]
fn other_statuses_and_transport_do_not_start_cooldown() {
    for status in [200, 403, 429, 500, 503] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let lookups = Cell::new(0);
        let mut provider = HttpProvider::new(config(&listener, Api::OpenAi), |_: &str| {
            lookups.set(lookups.get() + 1);
            Ok("fixture-key".into())
        })
        .unwrap();
        let now = Instant::now();
        let join = serve(
            listener,
            status,
            if status == 200 { SUCCESS } else { PRIVATE },
        );
        let first = provider.complete_with_clock(&call(1), || Ok(()), || now);
        match status {
            200 => assert_eq!(first.unwrap().cost, 7),
            403 | 429 => assert_eq!(first.unwrap().cost, 0),
            _ => assert_eq!(first.err().unwrap(), "uncertain provider response"),
        }
        let listener = join.join().unwrap();
        let join = serve(listener, 200, SUCCESS);
        assert_eq!(
            provider
                .complete_with_clock(&call(2), || Ok(()), || now)
                .unwrap()
                .cost,
            7
        );
        assert_eq!(lookups.get(), 2);
        no_connection(&join.join().unwrap());
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cfg = config(&listener, Api::OpenAi);
    drop(listener);
    let lookups = Cell::new(0);
    let mut provider = HttpProvider::new(cfg, |_: &str| {
        lookups.set(lookups.get() + 1);
        Ok("fixture-key".into())
    })
    .unwrap();
    for n in [1, 2] {
        assert_eq!(
            provider.complete(&call(n)).err().unwrap(),
            "uncertain provider transport"
        );
    }
    assert_eq!(lookups.get(), 2);
}

#[test]
fn reasoning_effort_none_only_for_openai_nano_fast_tier() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let input = json!({"prompt": "hi"});
    let input = input.as_object().unwrap();
    let body = |api, model: &str| {
        let mut cfg = config(&listener, api);
        cfg.model = model.into();
        request_body(&cfg, input).unwrap()
    };
    for model in [
        "gpt-5.4-nano",
        "gpt-5.4-nano-2026-03-01",
        "openai/gpt-5.4-nano",
        "openai/gpt-5.4-nano-2026-03-01",
    ] {
        assert_eq!(
            body(Api::OpenAi, model)["reasoning_effort"],
            "none",
            "{model}"
        );
    }
    for model in ["gpt-5.4", "gpt-5.4-mini", "fixture-model"] {
        assert!(body(Api::OpenAi, model).get("reasoning_effort").is_none());
    }
    for model in ["gpt-5.4-nano", "claude-fixture"] {
        assert!(
            body(Api::Anthropic, model)
                .get("reasoning_effort")
                .is_none()
        );
    }
}

#[test]
fn cooldown_is_per_instance_only() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut first = HttpProvider::new(config(&listener, Api::OpenAi), |_: &str| {
        Ok("fixture-key".into())
    })
    .unwrap();
    let mut second = HttpProvider::new(config(&listener, Api::OpenAi), |_: &str| {
        Ok("other-key".into())
    })
    .unwrap();
    let join = serve(listener, 402, PRIVATE);
    assert!(first.complete(&call(1)).is_err());
    let join = serve(join.join().unwrap(), 200, SUCCESS);
    assert_eq!(second.complete(&call(2)).unwrap().cost, 7);
    no_connection(&join.join().unwrap());
}
