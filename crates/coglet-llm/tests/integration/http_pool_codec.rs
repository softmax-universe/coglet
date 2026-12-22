//! Codec + actual TCP composition only, NOT private Store/live permission proof.
use coglet_llm::{
    Call, Completion,
    http::{Api, HttpConfig, pool::Prepared},
    pool_http::{Control, Error, Gate, Phase, Result},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const BOUND: Duration = Duration::from_secs(5);
const SECRET: &str = "synthetic-secret-only";
struct Host {
    allowed: Arc<AtomicBool>,
    retained: bool,
}
impl Gate for Host {
    type Writer<'a> = ();
    fn with_writer<T>(
        &mut self,
        _: Phase,
        control: &Control<'_>,
        f: impl FnOnce(&mut ()) -> Result<T>,
    ) -> Result<T> {
        if !self.allowed.load(Ordering::Acquire) {
            return Err(Error::Denied);
        }
        control.check()?;
        f(&mut ())
    }
}
fn call() -> Call {
    Call {
        coglet: "test".into(),
        provider: "subscription-pool".into(),
        ceiling: 4096,
        request: json!({"id":"1".repeat(32),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"small","input":{"prompt":"hi"}}),
    }
}
fn config(address: std::net::SocketAddr, api: Api) -> HttpConfig {
    HttpConfig {
        api,
        endpoint: format!("http://{address}/v1/messages"),
        model: "pinned-model".into(),
        secret_name: "pool".into(),
        max_output_tokens: 16,
        max_prompt_bytes: 64,
        input_micro_per_token: 2,
        output_micro_per_token: 3,
        timeout: BOUND,
        chat: Default::default(),
    }
}
fn control(cancelled: &AtomicBool) -> Control<'_> {
    Control {
        deadline: Instant::now() + BOUND,
        cancelled,
    }
}
fn request(stream: &mut TcpStream) -> Vec<u8> {
    stream.set_read_timeout(Some(BOUND)).unwrap();
    let mut raw = Vec::new();
    loop {
        let mut buf = [0; 4096];
        let n = stream.read(&mut buf).unwrap();
        assert_ne!(n, 0);
        raw.extend_from_slice(&buf[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = std::str::from_utf8(&raw[..i]).unwrap();
            let n: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .unwrap()
                .parse()
                .unwrap();
            if raw.len() == i + 4 + n {
                return raw;
            }
        }
    }
}
fn success(api: Api) -> Value {
    match api {
        Api::OpenAi | Api::OpenRouter => {
            json!({"choices":[{"message":{"content":"answer"}}],"usage":{"prompt_tokens":2,"completion_tokens":3}})
        }
        Api::Anthropic => {
            json!({"content":[{"type":"text","text":"answer"}],"usage":{"input_tokens":2,"output_tokens":3}})
        }
        Api::Gemini => {
            json!({"candidates":[{"content":{"parts":[{"text":"answer"}]}}],"usageMetadata":{"promptTokenCount":2,"candidatesTokenCount":3}})
        }
    }
}
fn run(
    api: Api,
    status: u16,
    body: Vec<u8>,
    reject_retention: bool,
) -> (Result<()>, bool, Vec<u8>) {
    run_input(api, status, body, reject_retention, &call(), None)
}

fn run_input(
    api: Api,
    status: u16,
    body: Vec<u8>,
    reject_retention: bool,
    call: &Call,
    cached: Option<u64>,
) -> (Result<()>, bool, Vec<u8>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let raw = request(&mut stream);
        stream.set_write_timeout(Some(BOUND)).unwrap();
        write!(
            stream,
            "HTTP/1.1 {status} fixture\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body).unwrap();
        raw
    });
    let prepared = Prepared::new(config(address, api), call, &mut |_: &str| {
        Ok(SECRET.to_owned())
    })
    .unwrap();
    let mut host = Host {
        allowed: Arc::new(AtomicBool::new(true)),
        retained: false,
    };
    let mut retained = false;
    let result = prepared.dispatch(
        &mut host,
        &control(&AtomicBool::new(false)),
        |_, completion: &Completion| {
            if reject_retention {
                return Err(Error::Denied);
            }
            assert_eq!(completion.reply["request_id"], "1".repeat(32));
            assert_eq!(completion.reply["output"]["text"], "answer");
            assert_eq!(completion.cost, 13);
            assert_eq!(completion.reply["output"]["cached_tokens"].as_u64(), cached);
            retained = true;
            Ok(())
        },
    );
    host.retained = retained;
    (result, host.retained, server.join().unwrap())
}
#[test]
fn both_provider_codecs_use_real_tcp_and_borrowed_validated_receipt() {
    let system = "é".repeat(31);
    let mut split = call();
    split.request["input"] = json!({"system":system,"user":"hi"});
    for (api, call) in [
        (Api::OpenAi, call()),
        (Api::Anthropic, call()),
        (Api::OpenAi, split.clone()),
        (Api::Anthropic, split),
    ] {
        let use_system = call.request["input"].get("system").is_some();
        let mut response = success(api);
        let cached = (use_system && matches!(api, Api::OpenAi)).then_some(2);
        if let Some(tokens) = cached {
            response["usage"]["prompt_tokens_details"] = json!({"cached_tokens":tokens});
        }
        let (result, retained, raw) = run_input(
            api,
            200,
            serde_json::to_vec(&response).unwrap(),
            false,
            &call,
            cached,
        );
        assert_eq!((result, retained), (Ok(()), true));
        let i = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let body: Value = serde_json::from_slice(&raw[i + 4..]).unwrap();
        assert_eq!(body["model"], "pinned-model");
        assert_eq!(body["stream"], false);
        let mut messages = vec![json!({"role":"user","content":"hi"})];
        let head = std::str::from_utf8(&raw[..i]).unwrap();
        match api {
            Api::OpenAi | Api::OpenRouter => {
                assert_eq!(body["max_completion_tokens"], 16);
                assert!(body.get("max_tokens").is_none());
                assert!(head.contains(&format!("Authorization: Bearer {SECRET}")));
                if use_system {
                    messages.insert(0, json!({"role":"system","content":system}));
                }
            }
            Api::Anthropic => {
                assert_eq!(body["max_tokens"], 16);
                assert!(body.get("max_completion_tokens").is_none());
                assert!(head.contains(&format!("x-api-key: {SECRET}")));
                assert!(head.contains("anthropic-version: 2023-06-01"));
                assert_eq!(
                    body["system"],
                    if use_system {
                        json!(system)
                    } else {
                        Value::Null
                    }
                );
            }
            Api::Gemini => unreachable!(),
        }
        assert_eq!(body["messages"], json!(messages));
    }
}

#[test]
fn invalid_or_credential_reflecting_receipts_never_reach_retention() {
    for api in [Api::OpenAi, Api::Anthropic] {
        let valid = success(api);
        let mut absent = valid.clone();
        absent.as_object_mut().unwrap().remove("usage");
        let mut excessive = valid.clone();
        match api {
            Api::OpenAi | Api::OpenRouter => excessive["usage"]["completion_tokens"] = json!(17),
            Api::Anthropic => excessive["usage"]["output_tokens"] = json!(17),
            Api::Gemini => excessive["usageMetadata"]["candidatesTokenCount"] = json!(17),
        };
        let mut reflected = valid.clone();
        match api {
            Api::OpenAi | Api::OpenRouter => {
                reflected["choices"][0]["message"]["content"] = json!(SECRET)
            }
            Api::Anthropic => reflected["content"][0]["text"] = json!(SECRET),
            Api::Gemini => {
                reflected["candidates"][0]["content"]["parts"][0]["text"] = json!(SECRET)
            }
        };
        let mut unsupported = valid.clone();
        match api {
            Api::OpenAi | Api::OpenRouter => {
                unsupported["choices"][0]["message"]["tool_calls"] = json!([])
            }
            Api::Anthropic => unsupported["usage"]["cache_read_input_tokens"] = json!(1),
            Api::Gemini => {
                unsupported["candidates"][0]["content"]["parts"][0]["functionCall"] =
                    json!({"name":"x","args":{}})
            }
        };
        let mut invalid = vec![absent, excessive, reflected, unsupported];
        if matches!(api, Api::OpenAi) {
            invalid.extend([json!(-1), json!(3), json!("1"), json!(0.5)].map(|cached| {
                let mut bad = valid.clone();
                bad["usage"]["prompt_tokens_details"] = json!({"cached_tokens":cached});
                bad
            }));
        }
        for bad in invalid {
            let (result, retained, _) = run(api, 200, serde_json::to_vec(&bad).unwrap(), false);
            assert_eq!(result, Err(Error::Unsupported));
            assert!(!retained);
        }
    }
    let (result, retained, _) = run(Api::OpenAi, 200, b"not-json".to_vec(), false);
    assert_eq!(result, Err(Error::Unsupported));
    assert!(!retained);
}
#[test]
fn generic_http_refusals_stay_uncertain_and_retention_failure_is_not_success() {
    for status in [400, 401, 403, 404, 413, 422, 429, 500] {
        let (result, retained, _) = run(Api::OpenAi, status, b"{}".to_vec(), false);
        assert_eq!(result, Err(Error::Unsupported));
        assert!(!retained);
    }
    let (result, retained, _) = run(
        Api::OpenAi,
        200,
        serde_json::to_vec(&success(Api::OpenAi)).unwrap(),
        true,
    );
    assert_eq!(result, Err(Error::Denied));
    assert!(!retained);
}
#[test]
fn secret_lookup_revocation_prevents_even_connect() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let permission = allowed.clone();
    let prepared = Prepared::new(
        config(address, Api::OpenAi),
        &call(),
        &mut move |_: &str| {
            permission.store(false, Ordering::Release);
            Ok(SECRET.to_owned())
        },
    )
    .unwrap();
    assert_eq!(
        prepared.dispatch(
            &mut Host {
                allowed,
                retained: false
            },
            &control(&AtomicBool::new(false)),
            |_, _| panic!("no retention")
        ),
        Err(Error::Denied)
    );
    listener.set_nonblocking(true).unwrap();
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
}
#[test]
fn configured_deadline_includes_blocking_secret_preparation() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut cfg = config(address, Api::OpenAi);
    cfg.timeout = Duration::from_millis(10);
    let prepared = Prepared::new(cfg, &call(), &mut |_: &str| {
        thread::sleep(Duration::from_millis(20));
        Ok(SECRET.to_owned())
    })
    .unwrap();
    assert_eq!(
        prepared.dispatch(
            &mut Host {
                allowed: Arc::new(AtomicBool::new(true)),
                retained: false
            },
            &control(&AtomicBool::new(false)),
            |_, _| panic!("no retention")
        ),
        Err(Error::Deadline)
    );
    listener.set_nonblocking(true).unwrap();
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
}
#[test]
fn invalid_input_and_endpoint_refuse_before_secret_lookup() {
    let address = "127.0.0.1:1234".parse().unwrap();
    for mode in 0..11 {
        let mut cfg = config(address, Api::OpenAi);
        let mut call = call();
        match mode {
            0 => cfg.endpoint = "https://example.test/messages".into(),
            1 => call.request["input"]["extra"] = json!(true),
            2 => call.ceiling = 1,
            3 => call.request["id"] = json!("bad"),
            4 => call.request["input"]["prompt"] = json!("x".repeat(65)),
            5 => call.request["extra"] = json!(true),
            6 => cfg.endpoint = "http://127.0.0.1:1234/messages?query".into(),
            7 => call.request["input"] = json!({"system":"é".repeat(32),"user":"x"}),
            8 => call.request["input"] = json!({"system":"policy","prompt":"legacy"}),
            _ => {
                call.request["input"] =
                    json!({"system":"policy","user":"request","prompt":"legacy"})
            }
        };
        assert!(matches!(
            Prepared::new(cfg, &call, &mut |_: &str| {
                panic!("secret lookup on invalid request")
            }),
            Err(Error::InvalidRequest)
        ));
    }
}
// The production Gate is still absent. This fixture proves that the codec's
// validated receipt can be retained using the actual borrowed writer lifetime.
struct DbGate {
    connection: rusqlite::Connection,
}
impl Gate for DbGate {
    type Writer<'a> = rusqlite::Transaction<'a>;
    fn with_writer<T>(
        &mut self,
        phase: Phase,
        control: &Control<'_>,
        f: impl FnOnce(&mut Self::Writer<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| Error::Denied)?;
        control.check()?;
        let value = f(&mut tx)?;
        if phase == Phase::Retain {
            let n = tx
                .execute("INSERT INTO audit VALUES('retained')", [])
                .map_err(|_| Error::Denied)?;
            if n != 1 {
                return Err(Error::Denied);
            }
        }
        control.check()?;
        tx.commit().map_err(|_| Error::Denied)?;
        Ok(value)
    }
}
struct TestDirectory(std::path::PathBuf);
impl TestDirectory {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("pool-codec-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn validated_receipt_and_audit_share_actual_sqlite_writer_and_rollback() {
    for suppress in [false, true] {
        let directory = TestDirectory::new();
        let path = directory.0.join("fixture.db");
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE retained(reply BLOB NOT NULL,cost INTEGER NOT NULL);CREATE TABLE audit(event TEXT NOT NULL);").unwrap();
        if suppress {
            connection.execute_batch("CREATE TRIGGER refuse_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            request(&mut stream);
            let body = serde_json::to_vec(&success(Api::OpenAi)).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        });
        let prepared = Prepared::new(config(address, Api::OpenAi), &call(), &mut |_: &str| {
            Ok(SECRET.to_owned())
        })
        .unwrap();
        let result = prepared.dispatch(
            &mut DbGate { connection },
            &control(&AtomicBool::new(false)),
            |tx, receipt| {
                let raw = serde_json::to_vec(&receipt.reply).unwrap();
                if tx
                    .execute(
                        "INSERT INTO retained VALUES(?1,?2)",
                        rusqlite::params![raw, receipt.cost],
                    )
                    .map_err(|_| Error::Denied)?
                    != 1
                {
                    return Err(Error::Denied);
                }
                Ok(())
            },
        );
        server.join().unwrap();
        assert_eq!(result, if suppress { Err(Error::Denied) } else { Ok(()) });
        let reopened = rusqlite::Connection::open(&path).unwrap();
        for table in ["retained", "audit"] {
            let count: i64 = reopened
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, i64::from(!suppress));
        }
        if !suppress {
            let (raw, cost): (Vec<u8>, i64) = reopened
                .query_row("SELECT reply,cost FROM retained", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            assert_eq!(cost, 13);
            let reply: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(reply["request_id"], "1".repeat(32));
            assert_eq!(reply["output"]["text"], "answer");
        }
    }
}
