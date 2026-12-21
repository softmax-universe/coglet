use super::*;
use crate::realtime::{
    LlmRealtimeMinter, MintError, RealtimeMinter, RealtimeSettings, SecretAccess,
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, Ordering},
};

fn fixture(body: &str) -> (tempfile::TempDir, BrokerSecretStore) {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("broker");
    fs::write(&exe, format!("#!/usr/bin/python3\n{body}\n")).unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    let store = BrokerSecretStore::new(BrokerSettings {
        executable: exe.to_str().unwrap().into(),
        python_executable: "/usr/bin/python3".into(),
        secrets: BTreeMap::from([
            ("openai".into(), BrokerProvider::OpenaiRealtime),
            ("gemini".into(), BrokerProvider::GeminiLive),
        ]),
        timeout_secs: 1,
    })
    .unwrap();
    (dir, store)
}
#[test]
fn exact_scope_binding_private_capture_and_no_cache() {
    let (dir, mut store) = fixture(
        "import os,sys\na=sys.argv[1:]\nassert a[:2]==['exec','--scope']\nscope=a[2]\nassert a[3:7]==['--reason','coglet authorized realtime token mint','--','/usr/bin/python3']\nassert a[7:10]==['-I','-c',\"import os,sys; sys.stdout.write(os.environ[sys.argv[1]])\"]\nenv={'openai.inference':'OPENAI_API_KEY','gemini.inference':'GEMINI_API_KEY'}[scope]\nassert a[10]==env\np=os.path.join(os.path.dirname(__file__),'calls')\nwith open(p,'a') as f: f.write('call\\n')\nos.environ[env]='fixture-key'\nos.execv(sys.executable, [sys.executable]+a[7:])",
    );
    assert_eq!(store.get("openai").unwrap(), "fixture-key");
    assert_eq!(store.get("gemini").unwrap(), "fixture-key");
    assert_eq!(store.get("openai").unwrap(), "fixture-key");
    assert_eq!(
        fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    assert!(store.get("untrusted-scope").is_err());
    assert_eq!(
        fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    assert!(!format!("{store:?}").contains("fixture-key"));
}
#[test]
fn bb_phone_scope_binding_and_realtime_route() {
    let (_dir, mut store) = fixture(
        "import os,sys\na=sys.argv[1:]\nassert a[:3]==['exec','--scope','user/openai-bb-phone']\nassert a[10]=='OPENAI_API_KEY'\nos.environ['OPENAI_API_KEY']='fixture-bb-phone-key'\nos.execv(sys.executable, [sys.executable]+a[7:])",
    );
    let provider: BrokerProvider = serde_json::from_str("\"openai_bb_phone\"").unwrap();
    assert!(matches!(provider, BrokerProvider::OpenaiBbPhone));
    assert_eq!(provider.route(), "openai_realtime");
    store.settings.secrets.insert("openai".into(), provider);
    assert_eq!(store.get("openai").unwrap(), "fixture-bb-phone-key");

    let mut value = settings(&store.settings.executable);
    value["broker"]["secrets"]["openai"] = json!("openai_bb_phone");
    let minter = serde_json::from_value::<RealtimeSettings>(value)
        .unwrap()
        .build()
        .unwrap();
    assert!(minter.has_route("openai_realtime"));
}
#[test]
fn rejects_failure_output_overflow_and_malformed_keys() {
    for body in [
        "import sys; print('fixture-secret'); sys.exit(1)",
        "print('fixture-secret')", // newline/logs are never credentials
        "import sys; sys.stdout.write('x'*20000)",
        "pass",
        "import sys; sys.stdout.buffer.write(b'\\xff')",
    ] {
        let (_dir, mut store) = fixture(body);
        assert_eq!(store.get("openai").unwrap_err().to_string(), UNAVAILABLE);
    }
}
#[test]
fn bounded_broker_and_descendant_open_pipe_are_killed() {
    for body in [
        "import time; time.sleep(30)",
        "import os,time\nif os.fork()==0: time.sleep(30)\nelse: os._exit(0)",
    ] {
        let (_dir, mut store) = fixture(body);
        let start = Instant::now();
        assert!(store.get("openai").is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
fn settings(exe: &str) -> serde_json::Value {
    json!({"broker":{"executable":exe,"python_executable":"/usr/bin/python3","timeout_secs":1,
        "secrets":{"openai":"openai_realtime","gemini":"gemini_live"}},
        "routes":[{"route":"openai_realtime","endpoint":"http://127.0.0.1:1/mint","model":"test","secret_name":"openai","ttl_secs":60}]})
}
#[test]
fn host_policy_is_closed_and_build_never_vends() {
    let (dir, _store) = fixture("raise RuntimeError('must not execute on startup')");
    let value = settings(dir.path().join("broker").to_str().unwrap());
    let minter = serde_json::from_value::<RealtimeSettings>(value.clone())
        .unwrap()
        .build()
        .unwrap();
    assert!(minter.has_route("openai_realtime"));
    for change in ["cross-provider", "relative", "timeout", "unknown-secret"] {
        let mut v = value.clone();
        match change {
            "cross-provider" => v["routes"][0]["secret_name"] = json!("gemini"),
            "relative" => v["broker"]["executable"] = json!("broker"),
            "timeout" => v["broker"]["timeout_secs"] = json!(11),
            _ => v["routes"][0]["secret_name"] = json!("wire-selected"),
        }
        assert!(
            serde_json::from_value::<RealtimeSettings>(v)
                .unwrap()
                .build()
                .is_err(),
            "{change}"
        );
    }
    // The legacy AWS Secrets Manager policy is gone: its fields no longer parse.
    for (key, legacy) in [
        ("secrets", json!({"openai": "aws-id"})),
        ("aws_executable", json!("/usr/bin/aws")),
        ("aws_timeout_secs", json!(5)),
    ] {
        let mut v = value.clone();
        v[key] = legacy;
        assert!(
            serde_json::from_value::<RealtimeSettings>(v).is_err(),
            "{key}"
        );
    }
    let mut v = value;
    v["broker"]["secrets"]["openai"] = json!("user/github");
    assert!(serde_json::from_value::<RealtimeSettings>(v).is_err());
}
struct Deny;
impl SecretAccess for Deny {
    fn with_secret(
        &self,
        _: &mut dyn FnMut(u64) -> std::result::Result<(), MintError>,
    ) -> std::result::Result<u64, MintError> {
        Err(MintError::PermissionDenied)
    }
}
#[test]
fn production_broker_route_refused_before_process_launch() {
    let (dir, _store) = fixture("from pathlib import Path; Path(__file__+'.called').touch()");
    let exe = dir.path().join("broker");
    let minter = serde_json::from_value::<RealtimeSettings>(settings(exe.to_str().unwrap()))
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(
        minter.mint_guarded("openai_realtime", &Deny),
        Err(MintError::PermissionDenied)
    );
    assert!(!dir.path().join("broker.called").exists());
}
struct Custody(AtomicBool);
impl SecretAccess for Custody {
    fn with_secret(
        &self,
        action: &mut dyn FnMut(u64) -> std::result::Result<(), MintError>,
    ) -> std::result::Result<u64, MintError> {
        self.0.store(true, Ordering::SeqCst);
        let result = action(1);
        self.0.store(false, Ordering::SeqCst);
        result?;
        Ok(1)
    }
}
#[test]
fn broker_secret_acquisition_ends_before_provider_http() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::Arc,
    };
    let (_dir, store) = fixture("import sys; sys.stdout.write('fixture-key')");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let guard = Arc::new(Custody(AtomicBool::new(false)));
    let seen = guard.clone();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            if let Ok((s, _)) = listener.accept() {
                break s;
            }
            assert!(Instant::now() < deadline, "no provider HTTP");
            thread::sleep(Duration::from_millis(2));
        };
        assert!(!seen.0.load(Ordering::SeqCst));
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut bytes = [0; 8192];
        let n = stream.read(&mut bytes).unwrap();
        assert!(
            String::from_utf8_lossy(&bytes[..n])
                .to_ascii_lowercase()
                .contains("authorization: bearer fixture-key")
        );
        let body = r#"{"value":"ephemeral-fixture","expires_at":61}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
    });
    let mut store = Some(store);
    let minter = LlmRealtimeMinter::new(
        vec![coglet_llm::realtime_token::RealtimeTokenConfig {
            provider: coglet_llm::realtime_token::RealtimeProvider::OpenAiRealtime,
            endpoint: format!("http://{addr}/mint"),
            model: "test".into(),
            voice: None,
            secret_name: "openai".into(),
            ttl: Duration::from_secs(60),
            timeout: Duration::from_secs(2),
        }],
        || Ok(store.take().unwrap()),
    )
    .unwrap();
    let response = minter
        .mint_guarded("openai_realtime", guard.as_ref())
        .unwrap();
    assert_eq!(response["token"], "ephemeral-fixture");
    assert!(!response.to_string().contains("fixture-key"));
    server.join().unwrap();
}
