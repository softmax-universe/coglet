use super::*;
use ed25519_dalek::{Signer, SigningKey};
use std::{os::unix::fs::PermissionsExt, path::Path};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

fn archived() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../conformance/fixtures/hub0/local-producer/policy_local_replies.json"
    ))
    .unwrap()
}

fn binding(request: &Value, router: &str) -> AppliedBinding {
    let string = |value: &Value| value.as_str().unwrap().to_owned();
    AppliedBinding {
        socket: "/unused/socket".into(),
        producer_uid: unsafe { libc::geteuid() },
        principal: string(&request["principal"]),
        actor: string(&request["actor"]),
        target: string(&request["target"]),
        ticket: request["ticket"].as_str().map(str::to_owned),
        generation: request["params"]["generation"].as_u64().unwrap(),
        commit: string(&request["params"]["commit"]),
        executable_sha256: string(&request["params"]["executable_sha256"]),
        router: router.into(),
    }
}

fn decode(
    value: &Value,
    binding: &AppliedBinding,
    nonce: &str,
) -> Result<VerifiedReply, AppliedError> {
    verify_reply(&serde_json::to_vec(value).unwrap(), binding, nonce)
}

#[test]
fn archived_applied_and_failure_vectors() {
    let vectors = archived();
    let base_request: Value =
        serde_json::from_str(vectors["vectors"][0]["request"].as_str().unwrap()).unwrap();
    let router = vectors["vectors"][0]["reply"]["result"]["router"]
        .as_str()
        .unwrap();
    for vector in vectors["vectors"].as_array().unwrap() {
        let method = vector["method"].as_str().unwrap();
        if !matches!(method, METHOD | "failure") {
            continue;
        }
        let request: Value = serde_json::from_str(vector["request"].as_str().unwrap()).unwrap();
        let b = if method == METHOD {
            binding(&request, router)
        } else {
            binding(&base_request, router)
        };
        let result = decode(
            &vector["reply"],
            &b,
            request["nonce"].as_str().unwrap_or("n-1"),
        );
        match (method, vector["valid"].as_bool().unwrap()) {
            (METHOD, true) => assert!(
                matches!(result, Err(AppliedError::UnsupportedHistoricalRef)),
                "{}",
                vector["name"]
            ),
            ("failure", true) => assert!(
                matches!(
                    result,
                    Err(AppliedError::Local(EmergencyError::Refused { .. }))
                ),
                "{}",
                vector["name"]
            ),
            (_, false) => assert!(
                matches!(
                    result,
                    Err(AppliedError::Local(EmergencyError::InvalidReply))
                ),
                "{}",
                vector["name"]
            ),
            _ => unreachable!(),
        }
    }

    let b = binding(&base_request, router);
    for vector in vectors["raw"].as_array().unwrap() {
        let reply = vector["reply"].as_str().unwrap();
        let err = verify_reply(reply.as_bytes(), &b, "a-1").err().unwrap();
        assert_eq!(
            matches!(err, AppliedError::Local(EmergencyError::Refused { .. })),
            vector["valid"].as_bool().unwrap(),
            "{}",
            vector["name"]
        );
    }
}

fn signed_patch(key: &SigningKey, b: &AppliedBinding, mut value: Value) -> Value {
    value["signature"] = json!("0".repeat(128));
    let patch = Patch::from_value(value.clone()).unwrap();
    let signed = key.sign(&patch.preimage(&b.router, &b.target).unwrap());
    value["signature"] = json!(hex::encode(signed.to_bytes()));
    value
}

pub(in crate::kernel::promotion) fn current(code_boundary: bool) -> (AppliedBinding, Value) {
    let key = SigningKey::from_bytes(&[19; 32]);
    let vectors = archived();
    let installed = &vectors["vectors"][1];
    let req: Value = serde_json::from_str(installed["request"].as_str().unwrap()).unwrap();
    let mut b = binding(&req, &hex::encode(key.verifying_key().as_bytes()));
    b.generation = u64::MAX;
    b.commit = "a".repeat(64);
    let mut reply = installed["reply"].clone();
    reply["nonce"] = json!("test");
    let r = &mut reply["result"];
    r["router"] = json!(b.router);
    r["initial"]["router"] = json!(b.router);
    r["commit"] = json!(b.commit);
    r["generation"] = json!(b.generation);
    r["code"]["signed_ref"] = Value::Null;
    r["code"]["scope"]["method"] = json!("manage.patch");
    r["code"]["patch"] = signed_patch(
        &key,
        &b,
        json!({
            "revision": b.commit, "generation": b.generation,
            "files":[{"path":"bin/step.wasm","bytes":"00"},{"path":"empty","bytes":""},{"path":"old"}]
        }),
    );
    r["initial"]["code"] = r["code"].clone();
    if code_boundary {
        let base = "b".repeat(64);
        r["initial"]["code"]["patch"] = signed_patch(
            &key,
            &b,
            json!({
                "revision":base, "generation":1, "files":[{"path":"bin/step.wasm","bytes":"01"}]
            }),
        );
        r["code"]["patch"]["base"] = json!(base);
        r["code"]["patch"] = signed_patch(&key, &b, r["code"]["patch"].clone());
        let op = "e".repeat(32);
        r["code"]["operation_id"] = json!(op);
        r["boundary"] = json!({"kind":"code","trace_id":"8".repeat(32),"operation_id":op});
        r["receipt"]["operation_id"] = json!(op);
        r["receipt"]["step"] = json!(u64::MAX);
        r["record_offset"] = json!(u64::MAX);
    }
    (b, reply)
}

#[test]
fn closed_patch_replies_preserve_uint64_and_original_scopes() {
    for code_boundary in [false, true] {
        let (b, reply) = current(code_boundary);
        assert_eq!(decode(&reply, &b, "test").unwrap().result, reply["result"]);
        for (path, bad) in [
            ("/result/generation", json!(1.0)),
            ("/result/generation", json!(-1)),
            ("/result/initial/router", json!("c".repeat(64))),
            (
                "/result/initial/install/scope/method",
                json!("hub.git.push"),
            ),
            ("/result/receipt/operation_id", json!("0".repeat(32))),
            ("/result/code/patch/files/0/path", json!("../escape")),
            ("/result/code/patch/files/0/path", json!("bin/.GiT/file")),
            ("/result/code/patch/files/0/path", json!("x".repeat(129))),
            (
                "/result/code/patch/files/0/path",
                json!(vec!["a"; 33].join("/")),
            ),
            ("/result/code/patch/files/0/path", json!("old")),
            ("/result/code/patch/files/1/path", json!("bin/step.wasm")),
            ("/result/code/patch/files/0/bytes", json!("AA")),
            ("/result/code/patch/files/0/bytes", Value::Null),
            ("/result/code/signed_ref", json!([])),
            ("/result/receipt/error", json!([])),
            ("/result/code/scope", json!(["original", "manage.patch"])),
        ] {
            let mut bad_reply = reply.clone();
            *bad_reply.pointer_mut(path).unwrap() = bad;
            assert!(
                matches!(
                    decode(&bad_reply, &b, "test"),
                    Err(AppliedError::Local(EmergencyError::InvalidReply))
                ),
                "{path}"
            );
        }
        for (pointer, field) in [
            ("", "ticket"),
            ("/result/code", "signed_ref"),
            ("/result/receipt", "error"),
            ("/result/code/patch/files/2", "bytes"),
            ("/result/code/scope", "ticket"),
        ] {
            let mut bad_reply = reply.clone();
            bad_reply
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(field.into(), Value::Null);
            if pointer.is_empty() || field == "signed_ref" || field == "error" {
                bad_reply
                    .pointer_mut(pointer)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(field);
            }
            assert!(decode(&bad_reply, &b, "test").is_err(), "{pointer} {field}");
        }
        let line = serde_json::to_string(&reply).unwrap();
        for bad in [
            line.replacen(
                r#""path":"bin/step.wasm""#,
                r#""path":"bin/step.wasm","p\u0061th":"bin/step.wasm""#,
                1,
            ),
            line.replacen("18446744073709551615", "18446744073709551616", 1),
        ] {
            assert!(matches!(
                verify_reply(bad.as_bytes(), &b, "test"),
                Err(AppliedError::Local(EmergencyError::InvalidReply))
            ));
        }
    }
}

fn listen(path: &Path) -> UnixListener {
    let listener = UnixListener::bind(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    listener
}

async fn socket_case(
    change: impl FnOnce(&mut AppliedBinding, &mut Value),
    frame: impl FnOnce(Value) -> Vec<u8> + Send + 'static,
) -> (Result<AppliedAttestation, AppliedError>, Value, Vec<u8>) {
    let dir = tempfile::Builder::new().prefix("att-").tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (mut b, mut reply) = current(true);
    b.socket = dir.path().join("p");
    let listener = listen(&b.socket);
    change(&mut b, &mut reply);
    let client = AppliedClient::new(b).unwrap();
    let server = tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(s);
        let mut request = String::new();
        reader.read_line(&mut request).await.unwrap();
        let req: Value = serde_json::from_str(&request).unwrap();
        reply["nonce"] = req["nonce"].clone();
        let out = frame(reply);
        let _ = reader.get_mut().write_all(&out).await;
        (req, out)
    });
    let result = client.attest().await;
    let (req, out) = server.await.unwrap();
    (result, req, out)
}

fn line(reply: Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&reply).unwrap();
    bytes.push(b'\n');
    bytes
}

#[tokio::test]
async fn socket_preserves_exact_frame_and_sends_observation_only() {
    let (result, req, bytes) = socket_case(
        |_, _| {},
        |reply| {
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.resize(65_535, b' ');
            bytes.push(b'\n');
            bytes
        },
    )
    .await;
    let result = result.unwrap();
    assert_eq!(result.raw_reply(), bytes);
    assert_eq!(req["method"], METHOD);
    assert_eq!(
        req["params"],
        json!({
            "generation":u64::MAX, "commit":"a".repeat(64), "executable_sha256":result.result()["executable_sha256"]
        })
    );
    assert!(req["ticket"].is_null());
    assert_eq!(result.result()["receipt"]["step"], json!(u64::MAX));
    assert_eq!(result.result()["boundary"]["kind"], "code");
}

#[tokio::test]
async fn socket_refuses_bad_binding_and_pins_and_verifies_both_signatures() {
    let changes: [fn(&mut AppliedBinding, &mut Value); 7] = [
        |b, _| b.actor.push('x'),
        |b, _| b.ticket = Some("different".into()),
        |b, _| b.generation -= 1,
        |b, _| b.commit = "b".repeat(64),
        |b, _| b.executable_sha256 = "e".repeat(64),
        |b, _| b.router = "c".repeat(64),
        |b, _| b.target = format!("coglet:{}", "a".repeat(64)),
    ];
    for change in changes {
        let (result, _, _) = socket_case(change, line).await;
        assert!(matches!(
            result,
            Err(AppliedError::Local(EmergencyError::InvalidReply))
        ));
    }
    for initial in [false, true] {
        let (result, _, _) = socket_case(
            move |_, r| {
                let code = if initial {
                    &mut r["result"]["initial"]["code"]
                } else {
                    &mut r["result"]["code"]
                };
                code["patch"]["signature"] = json!("0".repeat(128));
            },
            line,
        )
        .await;
        assert!(matches!(result, Err(AppliedError::Signature)));
    }
    let (result, _, _) = socket_case(
        |b, r| {
            b.target = format!("coglet:{}", "a".repeat(64));
            r["target"] = json!(b.target);
            r["result"]["target"] = json!(b.target);
        },
        line,
    )
    .await;
    assert!(matches!(result, Err(AppliedError::Signature)));
}

#[tokio::test]
async fn socket_refuses_eof_malformed_oversize_and_error_frames() {
    let frames: [fn(Value) -> Vec<u8>; 6] = [
        |_| Vec::new(),
        |_| b"{}\n".to_vec(),
        |_| vec![255, b'\n'],
        |reply| serde_json::to_vec(&reply).unwrap(),
        |reply| {
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.resize(65_536, b' ');
            bytes.push(b'\n');
            bytes
        },
        |_| b"{\"version\":1,\"version\":1,\"ok\":false,\"nonce\":null}\n".to_vec(),
    ];
    for frame in frames {
        let (result, _, _) = socket_case(|_, _| {}, frame).await;
        assert!(matches!(
            result,
            Err(AppliedError::Local(EmergencyError::InvalidReply))
        ));
    }
    let (result, _, _) = socket_case(|_, _| {}, |reply| line(json!({
        "version":1,"ok":false,"nonce":reply["nonce"],"error":{"code":"unavailable","retryable":true}
    }))).await;
    assert!(matches!(
        result,
        Err(AppliedError::Local(EmergencyError::Refused {
            retryable: true,
            ..
        }))
    ));
}

#[tokio::test]
async fn socket_ownership_and_shared_client_capacity_fail_closed() {
    let dir = tempfile::Builder::new().prefix("att-").tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (mut b, _) = current(true);
    b.socket = dir.path().join("p");
    let _listener = listen(&b.socket);
    let (peer, _) = tokio::net::UnixStream::pair().unwrap();
    let wrong_uid = b.producer_uid.wrapping_add(1);
    assert!(matches!(
        super::super::local_emergency::authenticate_peer(&peer, wrong_uid),
        Err(EmergencyError::WrongPeer)
    ));
    let mut wrong = b.clone();
    wrong.producer_uid = wrong_uid;
    let c = AppliedClient::new(wrong).unwrap();
    assert!(matches!(
        c.attest().await,
        Err(AppliedError::Local(EmergencyError::UnsafeSocket))
    ));
    let c = AppliedClient::new(b).unwrap();
    let mut permits = Vec::new();
    for _ in 0..4 {
        permits.push(c.capacity.clone().try_acquire_owned().unwrap());
    }
    assert!(matches!(
        c.clone().attest().await,
        Err(AppliedError::Local(EmergencyError::Capacity))
    ));
}
