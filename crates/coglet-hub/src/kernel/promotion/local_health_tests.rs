use super::*;
use crate::kernel::promotion::{
    local_applied::{AppliedClient, tests::current},
    local_emergency::Refusal,
};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

fn archive() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../conformance/fixtures/hub0/local-producer/policy_local_replies.json"
    ))
    .unwrap()
}

pub(in crate::kernel::promotion) fn archived_good() -> Vec<Value> {
    archive()["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["method"] == METHOD && v["valid"] == true)
        .map(|v| v["reply"].clone())
        .collect()
}

fn line(v: Value) -> Vec<u8> {
    let mut line = serde_json::to_vec(&v).unwrap();
    line.push(b'\n');
    line
}

#[test]
fn archived_health_and_all_failure_codes() {
    let good = archived_good();
    let (mut binding, _) = current(true);
    let refusal_cases = [
        ("invalid_argument", Refusal::InvalidArgument),
        ("permission_denied", Refusal::PermissionDenied),
        ("conflict", Refusal::Conflict),
        ("resource_exhausted", Refusal::ResourceExhausted),
        ("unavailable", Refusal::Unavailable),
        ("unauthenticated", Refusal::Unauthenticated),
    ];
    let mut seen = [false; 6];
    for v in archive()["vectors"].as_array().unwrap() {
        if v["method"] != METHOD && v["method"] != "failure" {
            continue;
        }
        let request: Value = serde_json::from_str(v["request"].as_str().unwrap()).unwrap();
        let pins = &request["params"];
        let canonical = if pins["generation"] == 1 {
            &good[1]
        } else {
            &good[0]
        };
        let expected = &canonical["result"];
        let activation: Activation =
            serde_json::from_value(expected["activation"].clone()).unwrap();
        let code = expected["applied_operation_id"].as_str().unwrap();
        if v["method"] == METHOD {
            binding.principal = request["principal"].as_str().unwrap().into();
            binding.actor = request["actor"].as_str().unwrap().into();
            binding.target = request["target"].as_str().unwrap().into();
            binding.ticket = request["ticket"].as_str().map(str::to_owned);
            binding.generation = pins["generation"].as_u64().unwrap();
            binding.commit = pins["commit"].as_str().unwrap().into();
            binding.executable_sha256 = pins["executable_sha256"].as_str().unwrap().into();
        }
        let nonce = request["nonce"].as_str().unwrap();
        let got = read_reply(
            &line(v["reply"].clone()),
            &binding,
            nonce,
            &activation,
            code,
        );
        if v["valid"] == false {
            assert!(
                matches!(got, Err(EmergencyError::InvalidReply)),
                "{}",
                v["name"]
            );
        } else if v["method"] == METHOD {
            assert!(got.is_ok(), "{}", v["name"]);
        } else {
            let (index, (_, expected)) = refusal_cases
                .iter()
                .enumerate()
                .find(|(_, (wire, _))| v["reply"]["error"]["code"] == *wire)
                .unwrap();
            assert!(
                matches!(got, Err(EmergencyError::Refused { code, retryable })
                if code == *expected && v["reply"]["error"]["retryable"] == retryable),
                "{}",
                v["name"]
            );
            seen[index] = true;
        }
    }
    assert!(seen.into_iter().all(|item| item));
    let expected = &good[0]["result"];
    let activation = serde_json::from_value(expected["activation"].clone()).unwrap();
    for v in archive()["raw"].as_array().unwrap() {
        let got = read_reply(
            v["reply"].as_str().unwrap().as_bytes(),
            &binding,
            "a-1",
            &activation,
            expected["applied_operation_id"].as_str().unwrap(),
        );
        assert!(
            matches!(
                got,
                Err(EmergencyError::Refused { .. }) if v["valid"] == true
            ) || matches!(got, Err(EmergencyError::InvalidReply) if v["valid"] == false),
            "{}",
            v["name"]
        );
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    listener: Arc<UnixListener>,
    attestation: AppliedAttestation,
    reply: Value,
}

impl Fixture {
    async fn new(code_boundary: bool) -> Self {
        let dir = tempfile::Builder::new().prefix("hp-").tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (mut binding, applied) = current(code_boundary);
        binding.socket = dir.path().join("p");
        let listener = Arc::new(UnixListener::bind(&binding.socket).unwrap());
        std::fs::set_permissions(&binding.socket, std::fs::Permissions::from_mode(0o600)).unwrap();
        let task = send(&listener, applied, line);
        let attestation = AppliedClient::new(binding).unwrap().attest().await.unwrap();
        assert_eq!(task.await.unwrap().0["method"], "attest_applied");
        let mut reply = archived_good().remove(0);
        let envelope: Value = serde_json::from_slice(attestation.raw_reply()).unwrap();
        for key in ["principal", "actor", "target", "ticket", "daemon_instance"] {
            reply[key] = envelope[key].clone();
        }
        let value = attestation.result();
        for key in ["target", "generation", "commit", "executable_sha256"] {
            reply["result"][key] = value[key].clone();
        }
        reply["result"]["activation"] = value["boundary"].clone();
        reply["result"]["applied_operation_id"] = value["code"]["operation_id"].clone();
        Self {
            _dir: dir,
            listener,
            attestation,
            reply,
        }
    }

    async fn observe(
        &self,
        client: &mut HealthClient<'_>,
        reply: Value,
    ) -> Result<HealthObservation, HealthError> {
        let task = send(&self.listener, reply, line);
        let result = client.observe().await;
        assert_eq!(task.await.unwrap().0["method"], METHOD);
        result
    }
}

fn send(
    listener: &Arc<UnixListener>,
    mut reply: Value,
    frame: impl FnOnce(Value) -> Vec<u8> + Send + 'static,
) -> tokio::task::JoinHandle<(Value, Vec<u8>)> {
    let listener = listener.clone();
    tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(s);
        let mut bytes = Vec::new();
        reader.read_until(b'\n', &mut bytes).await.unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        reply["nonce"] = request["nonce"].clone();
        let out = frame(reply);
        let _ = reader.get_mut().write_all(&out).await;
        (request, out)
    })
}

#[tokio::test]
async fn socket_preserves_max_uint64_and_exact_frame_with_newline() {
    for code_boundary in [false, true] {
        let f = Fixture::new(code_boundary).await;
        let mut client = HealthClient::new(&f.attestation);
        let mut reply = f.reply.clone();
        reply["result"]["counters"] = json!({"attempted":u64::MAX,"committed":0,
            "failed":u64::MAX,"budget_exceeded":u64::MAX});
        reply["result"]["observation_sequence"] = json!(u64::MAX);
        let clock = &mut reply["result"]["clock"];
        clock["continuous_millis"] = json!(u64::MAX);
        clock["anchor_continuous_millis"] = json!(0);
        clock["anchor_logical_millis"] = json!(0);
        clock["logical_millis"] = json!(u64::MAX);
        let task = send(&f.listener, reply, |v| {
            let mut bytes = serde_json::to_vec(&v).unwrap();
            bytes.resize(65_535, b' ');
            bytes.push(b'\n');
            bytes
        });
        let observed = client.observe().await.unwrap();
        let (request, raw) = task.await.unwrap();
        assert_eq!(observed.raw_reply(), raw);
        assert_eq!(observed.result().generation, u64::MAX);
        assert_eq!(observed.result().observation_sequence, u64::MAX);
        assert_eq!(observed.result().counters().budget_exceeded, u64::MAX);
        assert_eq!(observed.result().clock().logical_millis, u64::MAX);
        assert_eq!(
            request["params"],
            json!({
                "generation": observed.result().generation, "commit": observed.result().commit,
                "executable_sha256": observed.result().executable_sha256
            })
        );
        assert_eq!(request["ticket"], f.reply["ticket"]);
    }
}

#[tokio::test]
async fn socket_rejects_mismatched_scope_code_and_bad_semantics() {
    let f = Fixture::new(true).await;
    let mut client = HealthClient::new(&f.attestation);
    for (pointer, bad) in [
        ("/principal", json!("other")),
        ("/actor", json!("other")),
        ("/target", json!("other")),
        ("/ticket", json!("other")),
        ("/result/generation", json!(0)),
        ("/result/commit", json!("b".repeat(64))),
        ("/result/executable_sha256", json!("c".repeat(64))),
        ("/result/applied_operation_id", json!("3".repeat(32))),
        ("/result/activation/trace_id", json!("5".repeat(32))),
        ("/result/activation/operation_id", json!("3".repeat(32))),
        (
            "/result/activation",
            json!({"kind":"install","operation_id":"8".repeat(32),"step":0}),
        ),
        ("/result/counters/committed", json!(u64::MAX)),
        ("/result/clock/anchor_logical_millis", json!(u64::MAX)),
        ("/result/clock/logical_millis", json!(61_002)),
        (
            "/result/admitted_capabilities",
            json!(["policy.apply", "clock.read"]),
        ),
        ("/result/clock/supervisor_boot", json!("x".repeat(129))),
    ] {
        let mut reply = f.reply.clone();
        *reply.pointer_mut(pointer).unwrap() = bad;
        assert!(
            matches!(
                f.observe(&mut client, reply).await,
                Err(HealthError::Local(EmergencyError::InvalidReply))
            ),
            "{pointer}"
        );
    }
    let mut reply = f.reply.clone();
    reply["daemon_instance"] = json!("9".repeat(64));
    assert!(matches!(
        f.observe(&mut client, reply).await,
        Err(HealthError::DomainChanged)
    ));
    let mut reply = f.reply.clone();
    reply["result"]["clock"]["logical_millis"] = json!(61_001);
    assert!(
        f.observe(&mut client, reply).await.is_ok(),
        "one ms tolerance"
    );
}

#[tokio::test]
async fn socket_ordering_rejects_regressions_without_replacing_high_water() {
    let f = Fixture::new(true).await;
    let mut client = HealthClient::new(&f.attestation);
    f.observe(&mut client, f.reply.clone()).await.unwrap();
    let mut next = f.reply.clone();
    next["result"]["observation_sequence"] = json!(5);
    for (pointer, value, domain) in [
        ("/result/observation_sequence", json!(4), false),
        ("/result/observation_sequence", json!(3), false),
        (
            "/result/counters",
            json!({"attempted":4,"committed":3,"failed":1,"budget_exceeded":1}),
            false,
        ),
        (
            "/result/counters",
            json!({"attempted":5,"committed":2,"failed":3,"budget_exceeded":1}),
            false,
        ),
        (
            "/result/counters",
            json!({"attempted":5,"committed":3,"failed":2,"budget_exceeded":0}),
            false,
        ),
        ("/result/clock/continuous_millis", json!(89_999), false),
        ("/result/clock/logical_millis", json!(60_999), false),
        (
            "/result/clock/runtime_boundary_millis",
            json!(60_499),
            false,
        ),
        ("/result/producer_instance", json!("8".repeat(64)), true),
        (
            "/result/clock/supervisor_boot",
            json!("different-boot"),
            true,
        ),
        ("/result/clock/runtime_anchor", json!("8".repeat(64)), true),
        ("/result/clock/anchor_logical_millis", json!(1_001), true),
        (
            "/result/clock/anchor_continuous_millis",
            json!(29_999),
            true,
        ),
    ] {
        let mut bad = next.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let err = f.observe(&mut client, bad).await.unwrap_err();
        assert!(
            if domain {
                matches!(err, HealthError::DomainChanged)
            } else {
                matches!(err, HealthError::OutOfOrder)
            },
            "{pointer}: {err}"
        );
    }
    next["result"]["counters"] =
        json!({"attempted":6,"committed":3,"failed":2,"budget_exceeded":1});
    next["result"]["attempt_fence"] = json!("uncertain");
    assert_eq!(
        f.observe(&mut client, next)
            .await
            .unwrap()
            .result()
            .counters()
            .attempted,
        6
    );
}

#[tokio::test]
async fn socket_rejects_missing_extra_positional_and_duplicate_fields_at_every_depth() {
    let f = Fixture::new(true).await;
    let mut client = HealthClient::new(&f.attestation);
    for pointer in [
        "",
        "/result",
        "/result/activation",
        "/result/clock",
        "/result/counters",
    ] {
        let fields = f.reply.pointer(pointer).unwrap().as_object().unwrap();
        for field in fields.keys() {
            // The fixture server echoes the request nonce on every exchange.
            let task = send(&f.listener, f.reply.clone(), {
                let (pointer, field) = (pointer.to_owned(), field.clone());
                move |mut reply| {
                    reply
                        .pointer_mut(&pointer)
                        .unwrap()
                        .as_object_mut()
                        .unwrap()
                        .remove(&field);
                    line(reply)
                }
            });
            assert!(
                matches!(
                    client.observe().await,
                    Err(HealthError::Local(EmergencyError::InvalidReply))
                ),
                "missing {pointer}/{field}"
            );
            task.await.unwrap();
        }
        for array in [false, true] {
            let mut bad = f.reply.clone();
            let object = bad.pointer_mut(pointer).unwrap();
            if array && !pointer.is_empty() {
                *object = Value::Array(fields.values().cloned().collect());
            } else if !array {
                object["extra"] = json!(true);
            }
            let task = send(&f.listener, bad, move |v| {
                if pointer.is_empty() && array {
                    line(Value::Array(
                        v.as_object().unwrap().values().cloned().collect(),
                    ))
                } else {
                    line(v)
                }
            });
            assert!(
                matches!(
                    client.observe().await,
                    Err(HealthError::Local(EmergencyError::InvalidReply))
                ),
                "{pointer} array={array}"
            );
            task.await.unwrap();
        }
    }
    for (pointer, field, alias) in [
        ("", "ok", r"o\u006b"),
        ("/result", "producer_instance", r"produce\u0072_instance"),
        ("/result/counters", "attempted", r"attempte\u0064"),
        ("/result/clock", "runtime_anchor", r"runtime_ancho\u0072"),
        ("/result/activation", "trace_id", r"trace_i\u0064"),
    ] {
        let task = send(&f.listener, f.reply.clone(), move |reply| {
            let value = &reply.pointer(pointer).unwrap()[field];
            let field_value = format!("\"{field}\":{value}");
            let repeated = format!("{field_value},\"{alias}\":{value}");
            let raw = serde_json::to_string(&reply).unwrap();
            assert!(raw.contains(&field_value));
            format!("{}\n", raw.replacen(&field_value, &repeated, 1)).into_bytes()
        });
        assert!(
            matches!(
                client.observe().await,
                Err(HealthError::Local(EmergencyError::InvalidReply))
            ),
            "{field}"
        );
        task.await.unwrap();
    }
    let mut bad = f.reply.clone();
    bad["result"]["activation"]["step"] = Value::Null;
    assert!(matches!(
        f.observe(&mut client, bad).await,
        Err(HealthError::Local(EmergencyError::InvalidReply))
    ));
}

#[tokio::test]
async fn socket_rejects_bad_frames_and_timeout() {
    let f = Fixture::new(true).await;
    let mut client = HealthClient::new(&f.attestation);
    let frames: [fn(Value) -> Vec<u8>; 7] = [
        |_| Vec::new(),
        |_| b"{\n".to_vec(),
        |_| vec![255, b'\n'],
        |v| serde_json::to_vec(&v).unwrap(),
        |mut v| {
            v["method"] = json!("attest_applied");
            line(v)
        },
        |mut v| {
            v["nonce"] = json!("wrong");
            line(v)
        },
        |v| {
            let mut bytes = serde_json::to_vec(&v).unwrap();
            bytes.resize(65_536, b' ');
            bytes.push(b'\n');
            bytes
        },
    ];
    for frame in frames {
        let task = send(&f.listener, f.reply.clone(), frame);
        assert!(matches!(
            client.observe().await,
            Err(HealthError::Local(EmergencyError::InvalidReply))
        ));
        task.await.unwrap();
    }
    let task = send(&f.listener, f.reply.clone(), |v| {
        line(json!({
            "version":1,"ok":false,"nonce":v["nonce"],"error":{"code":"unavailable","retryable":true}
        }))
    });
    assert!(matches!(
        client.observe().await,
        Err(HealthError::Local(EmergencyError::Refused {
            code: Refusal::Unavailable,
            retryable: true
        }))
    ));
    task.await.unwrap();
    let task = tokio::spawn({
        let listener = f.listener.clone();
        async move {
            let (s, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(s);
            let mut request = String::new();
            reader.read_line(&mut request).await.unwrap();
            std::future::pending::<()>().await;
        }
    });
    assert!(matches!(
        client.observe().await,
        Err(HealthError::Local(EmergencyError::Timeout))
    ));
    task.abort();
    assert!(f.observe(&mut client, f.reply.clone()).await.is_ok());
}

#[tokio::test]
async fn health_uses_attested_uid_and_rechecks_socket_permissions() {
    use super::super::local_emergency::authenticate_peer;
    let f = Fixture::new(true).await;
    let binding = f.attestation.health_pins().0;
    let socket = tokio::net::UnixStream::connect(&binding.socket)
        .await
        .unwrap();
    assert!(matches!(
        authenticate_peer(&socket, binding.producer_uid.wrapping_add(1)),
        Err(EmergencyError::WrongPeer)
    ));
    let mut wrong = binding.clone();
    wrong.producer_uid = wrong.producer_uid.wrapping_add(1);
    assert!(matches!(
        AppliedClient::new(wrong).unwrap().attest().await,
        Err(super::super::local_applied::AppliedError::Local(
            EmergencyError::UnsafeSocket
        ))
    ));
    std::fs::set_permissions(&binding.socket, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(matches!(
        HealthClient::new(&f.attestation).observe().await,
        Err(HealthError::Local(EmergencyError::UnsafeSocket))
    ));
}

#[test]
fn capability_limit_and_unsigned_accounting_edges() {
    let mut capabilities = (0..4096).map(|i| format!("a.a{i:04}")).collect::<Vec<_>>();
    assert!(valid_capabilities(&capabilities));
    capabilities.push("z.long".into());
    assert!(!valid_capabilities(&capabilities));
    assert!(!valid_capabilities(&[format!("{}.x", "a".repeat(33))]));
    assert!(valid_capabilities(&[format!("{}.x", "a".repeat(32))]));
    let counters = HealthCounters {
        attempted: u64::MAX,
        committed: u64::MAX,
        failed: 0,
        budget_exceeded: 0,
    };
    assert!(counters.valid(AttemptFence::Clear));
    assert!(!counters.valid(AttemptFence::Uncertain));
}
