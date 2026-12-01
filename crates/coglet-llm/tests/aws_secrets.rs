#![cfg(unix)]
use coglet_llm::{
    Call, Provider,
    aws_secrets::AwsSecretStore,
    http::{Api, HttpConfig, HttpProvider, SecretStore},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};

fn fixture(script: &str, extra: Vec<OsString>, timeout: Duration) -> AwsSecretStore {
    let mut args = vec!["-c".into(), script.into(), "fixture".into()];
    args.extend(extra);
    AwsSecretStore::with_executable(
        BTreeMap::from([("provider-key".into(), "opaque id;not shell".into())]),
        timeout,
        "/bin/sh".into(),
        args,
    )
    .unwrap()
}
fn store(script: &str) -> AwsSecretStore {
    fixture(script, Vec::new(), Duration::from_secs(2))
}
#[test]
fn exact_allowlist_argv_and_cli_safety_environment() {
    let mut s = store(
        r#"
        test "$#" = 8 &&
        test "$1" = secretsmanager && test "$2" = get-secret-value &&
        test "$3" = --secret-id && test "$4" = 'opaque id;not shell' &&
        test "$5" = --version-stage && test "$6" = AWSCURRENT &&
        test "$7" = --output && test "$8" = json &&
        test "$AWS_MAX_ATTEMPTS" = 1 && test "$AWS_PAGER" = '' &&
        test "$AWS_CLI_AUTO_PROMPT" = off &&
        test "$AWS_IGNORE_CONFIGURED_ENDPOINT_URLS" = true || exit 9
        printf '%s' '{"SecretString":"synthetic-accessor-canary"}'
    "#,
    );
    assert!(s.get("opaque id;not shell").is_err());
    assert!(s.get("provider-key/other").is_err());
    assert!(s.get("provider-key").is_ok());
    let debug = format!("{s:?}");
    assert!(!debug.contains("opaque"));
    assert!(!debug.contains("synthetic-accessor-canary"));
}
#[test]
fn malformed_binary_missing_multivalue_and_duplicate_responses_are_sanitized() {
    for body in [
        "{}",
        "\u{000b}{}",
        "{}\u{000c}",
        "{\"SecretString\":\"[1,2]\"}",
        "{\"SecretString\":\"{multi-value}\"}",
        "[]",
        "null",
        "not-json",
        "{\"SecretString\":7}",
        "{\"SecretString\":\"\"}",
        "{\"SecretString\":\"a\\nb\"}",
        "{\"SecretBinary\":\"YQ==\"}",
        "{\"SecretString\":\"synthetic-accessor-canary\",\"SecretBinary\":null}",
        "{\"SecretString\":\"one\",\"SecretString\":\"two\"}",
        "{\"SecretString\":\"one\",}",
        "{\"SecretString\":\"one\"} {}",
        "{\"SecretString\":[\"one\",\"two\"]}",
    ] {
        // Payload is an argument, not interpolated shell source or a secret file.
        let mut s = fixture(
            "printf '%s' \"$1\"",
            vec![body.into()],
            Duration::from_secs(2),
        );
        let error = s.get("provider-key").unwrap_err();
        assert_eq!(error, "AWS secret unavailable");
        assert!(!format!("{s:?} {error:?}").contains("synthetic-accessor-canary"));
    }
    let mut s = store("printf '\\377'");
    assert!(s.get("provider-key").is_err());
    let mut s = store("printf '%s' '{\"SecretString\":\"ok\"}'");
    assert!(s.get("provider-key").is_ok());
}
#[test]
fn process_failure_stderr_overflow_timeout_and_spawn_error_are_sanitized() {
    for script in [
        "printf synthetic-accessor-canary >&2; exit 1",
        "printf synthetic-accessor-canary; exit 1",
        "while :; do printf '%4096s' x; done",
    ] {
        assert_eq!(
            store(script).get("provider-key").unwrap_err(),
            "AWS secret unavailable"
        );
    }
    // The descendant holds stdout open after the direct child exits. No reader
    // thread may block waiting for EOF beyond the configured execution deadline.
    let start = Instant::now();
    let mut s = fixture("sleep 1 & exit 0", Vec::new(), Duration::from_millis(50));
    assert_eq!(s.get("provider-key").unwrap_err(), "AWS secret unavailable");
    assert!(start.elapsed() < Duration::from_millis(800));
    let start = Instant::now();
    let mut s = fixture("exec sleep 5", Vec::new(), Duration::from_millis(50));
    assert!(s.get("provider-key").is_err());
    assert!(start.elapsed() < Duration::from_millis(800));
    let mut s = AwsSecretStore::with_executable(
        BTreeMap::from([("provider-key".into(), "opaque".into())]),
        Duration::from_secs(1),
        "/nonexistent/coglet-aws".into(),
        vec![],
    )
    .unwrap();
    assert_eq!(s.get("provider-key").unwrap_err(), "AWS secret unavailable");
}
#[test]
fn invalid_host_configuration_is_rejected() {
    for id in ["", "--endpoint-url", "bad\0id"] {
        assert!(
            AwsSecretStore::new(
                BTreeMap::from([("provider-key".into(), id.into())]),
                Duration::from_secs(1),
            )
            .is_err()
        );
    }
    assert!(AwsSecretStore::new(BTreeMap::new(), Duration::from_secs(1)).is_err());
    assert!(
        AwsSecretStore::new(
            BTreeMap::from([("provider-key".into(), "id".into())]),
            Duration::ZERO,
        )
        .is_err()
    );
}
#[test]
fn dispatch_resolves_rotation_and_canary_only_enters_http_auth() {
    let counter = std::env::temp_dir().join(format!("coglet-aws-count-{}", std::process::id()));
    // Contains only an invocation count, never a secret.
    std::fs::write(&counter, "0").unwrap();
    let secrets = fixture(
        r#"
        n=$(cat "$1"); n=$((n+1)); printf '%s' "$n" > "$1"
        printf '{"SecretString":"synthetic-accessor-canary-%s"}' "$n"
    "#,
        vec![counter.clone().into_os_string()],
        Duration::from_secs(2),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/complete", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for index in 1..=2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            loop {
                let mut buf = [0; 1024];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&raw[..pos]);
                    let len: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .map(|v| v.parse().unwrap())
                        })
                        .unwrap();
                    if raw.len() < pos + 4 + len {
                        continue;
                    }
                    let marker = format!("synthetic-accessor-canary-{index}");
                    assert!(
                        headers
                            .lines()
                            .any(|line| line == format!("authorization: Bearer {marker}"))
                    );
                    assert_eq!(headers.matches(&marker).count(), 1);
                    assert!(
                        !String::from_utf8_lossy(&raw[pos + 4..])
                            .contains("synthetic-accessor-canary")
                    );
                    break;
                }
            }
            let body = r#"{"error":{"message":"synthetic-accessor-canary"}}"#;
            write!(socket, "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let mut provider = HttpProvider::new(
        HttpConfig {
            api: Api::OpenAi,
            endpoint,
            model: "local-model".into(),
            secret_name: "provider-key".into(),
            max_output_tokens: 1,
            max_prompt_bytes: 16,
            input_micro_per_token: 0,
            output_micro_per_token: 0,
            timeout: Duration::from_secs(2),
        },
        secrets,
    )
    .unwrap();
    for _ in 0..2 {
        let reply = provider
            .complete(&Call {
                coglet: "local-test".into(),
                provider: "configured".into(),
                ceiling: 0,
                request: json!({"id":"1".repeat(32),"input":{"prompt":"hello"}}),
            })
            .unwrap();
        assert_eq!(reply.reply["error"]["code"], "permission_denied");
        assert!(
            !reply
                .reply
                .to_string()
                .contains("synthetic-accessor-canary")
        );
    }
    server.join().unwrap();
    assert_eq!(std::fs::read_to_string(&counter).unwrap(), "2");
    std::fs::remove_file(counter).unwrap();
}
