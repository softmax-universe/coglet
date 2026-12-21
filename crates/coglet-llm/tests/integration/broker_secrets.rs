#![cfg(unix)]
use coglet_llm::{
    Call, Provider,
    broker_secrets::{BrokerSecret, TokenBrokerStore},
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

// Fixture broker: prefix args are test data; mimics `token-broker exec` by
// running the reader with `SYNTH_KEY` set from `$KEY` (shell-quoted by the test).
fn fixture(script: &str, extra: Vec<OsString>, timeout: Duration) -> TokenBrokerStore {
    let mut args = vec!["-c".into(), script.into(), "fixture".into()];
    args.extend(extra);
    TokenBrokerStore::with_executable(
        BTreeMap::from([(
            "provider-key".into(),
            BrokerSecret::new("user/test;not shell", "SYNTH_KEY"),
        )]),
        timeout,
        "/bin/sh".into(),
        args,
    )
    .unwrap()
}
fn store(script: &str) -> TokenBrokerStore {
    fixture(script, Vec::new(), Duration::from_secs(2))
}
#[test]
fn exact_allowlist_argv_and_reader() {
    let mut s = store(
        r#"
        test "$#" = 11 &&
        test "$1" = exec && test "$2" = --scope && test "$3" = 'user/test;not shell' &&
        test "$4" = --reason && test "$5" = 'coglet llm secret read' && test "$6" = -- &&
        test "$7" = /bin/sh && test "$8" = -c && test "${10}" = sh && test "${11}" = SYNTH_KEY || exit 9
        shift 6; SYNTH_KEY=synthetic-accessor-canary exec "$@"
    "#,
    );
    assert!(s.get("user/test;not shell").is_err());
    assert!(s.get("provider-key/other").is_err());
    assert_eq!(s.get("provider-key").unwrap(), "synthetic-accessor-canary");
    let debug = format!("{s:?}");
    assert!(!debug.contains("user/test"));
    assert!(!debug.contains("synthetic-accessor-canary"));
}
const UNAVAIL: &str = "broker secret unavailable";
#[test]
fn malformed_empty_multiline_and_binary_outputs_are_sanitized() {
    for body in [
        "",
        "\n",
        "a\nb",
        "a b",
        "synthetic-accessor-canary\n",
        "tab\tsynthetic-accessor-canary",
    ] {
        let mut s = store(&format!("printf '%s' '{body}'"));
        let error = s.get("provider-key").unwrap_err();
        assert_eq!(error, UNAVAIL);
        assert!(!format!("{s:?} {error:?}").contains("synthetic-accessor-canary"));
    }
    let mut s = store("printf '\\377'");
    assert!(s.get("provider-key").is_err());
    let mut s = store("printf '%s' ok");
    assert_eq!(s.get("provider-key").unwrap(), "ok");
}
#[test]
fn process_failure_stderr_overflow_timeout_and_spawn_error_are_sanitized() {
    for script in [
        "printf synthetic-accessor-canary >&2; exit 1",
        "printf synthetic-accessor-canary; exit 1",
        "while :; do printf '%4096s' x; done",
    ] {
        assert_eq!(store(script).get("provider-key").unwrap_err(), UNAVAIL);
    }
    // The descendant holds stdout open after the direct child exits. No reader
    // thread may block waiting for EOF beyond the configured execution deadline.
    let start = Instant::now();
    let mut s = fixture("sleep 1 & exit 0", Vec::new(), Duration::from_millis(50));
    assert_eq!(s.get("provider-key").unwrap_err(), UNAVAIL);
    assert!(start.elapsed() < Duration::from_millis(800));
    let start = Instant::now();
    let mut s = fixture("exec sleep 5", Vec::new(), Duration::from_millis(50));
    assert!(s.get("provider-key").is_err());
    assert!(start.elapsed() < Duration::from_millis(800));
    let mut s = TokenBrokerStore::with_executable(
        BTreeMap::from([(
            "provider-key".into(),
            BrokerSecret::new("user/x", "SYNTH_KEY"),
        )]),
        Duration::from_secs(1),
        "/nonexistent/token-broker".into(),
        vec![],
    )
    .unwrap();
    assert_eq!(s.get("provider-key").unwrap_err(), UNAVAIL);
}
#[test]
fn invalid_host_configuration_is_rejected() {
    for (scope, env) in [
        ("", "SYNTH_KEY"),
        ("--scope", "SYNTH_KEY"),
        ("bad\0scope", "SYNTH_KEY"),
        ("user/x", ""),
        ("user/x", "lower"),
        ("user/x", "-A"),
        ("user/x", "A=B"),
    ] {
        assert!(
            TokenBrokerStore::new(
                BTreeMap::from([("provider-key".into(), BrokerSecret::new(scope, env))]),
                Duration::from_secs(1),
            )
            .is_err(),
            "{scope:?} {env:?}"
        );
    }
    assert!(TokenBrokerStore::new(BTreeMap::new(), Duration::from_secs(1)).is_err());
    assert!(
        TokenBrokerStore::new(
            BTreeMap::from([("provider-key".into(), BrokerSecret::new("user/x", "A"))]),
            Duration::ZERO,
        )
        .is_err()
    );
}
#[test]
fn production_reader_prints_only_the_injected_variable() {
    // Real default reader (`/bin/sh -c 'printf %s "$(printenv "$1")"'`) under a
    // fixture broker that injects the variable like `token-broker exec` does.
    let mut s = store(r#"shift 6; GEMINI_API_KEY=real-reader-canary exec "$@""#);
    assert!(
        s.get("provider-key").is_err(),
        "wrong variable name is empty"
    );
    let mut s = TokenBrokerStore::with_executable(
        BTreeMap::from([(
            "gemini".into(),
            BrokerSecret::new(coglet_llm::broker_secrets::GEMINI_SCOPE, coglet_llm::broker_secrets::GEMINI_ENV),
        )]),
        Duration::from_secs(2),
        "/bin/sh".into(),
        vec![
            "-c".into(),
            r#"test "$3" = user/coglet-gemini-api-key || exit 9; shift 6; GEMINI_API_KEY=real-reader-canary exec "$@""#.into(),
            "fixture".into(),
        ],
    )
    .unwrap();
    assert_eq!(s.get("gemini").unwrap(), "real-reader-canary");
}
#[test]
fn dispatch_resolves_rotation_and_canary_only_enters_http_auth() {
    let counter = std::env::temp_dir().join(format!("coglet-aws-count-{}", std::process::id()));
    // Contains only an invocation count, never a secret.
    std::fs::write(&counter, "0").unwrap();
    let secrets = fixture(
        r#"
        n=$(cat "$1"); n=$((n+1)); printf '%s' "$n" > "$1"
        shift 7; SYNTH_KEY="synthetic-accessor-canary-$n" exec "$@"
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
            // 403 is definitive but not debounced, so both dispatches exercise
            // fresh secret resolution and rotation rather than decline suppression.
            write!(
                socket,
                "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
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
            chat: Default::default(),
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
