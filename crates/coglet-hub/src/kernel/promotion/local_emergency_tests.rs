//! Socket fixture/closed-contract tests, NOT native daemon qualification.
use super::*;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use tokio::net::UnixListener;

fn binding(socket: PathBuf) -> EmergencyBinding {
    EmergencyBinding {
        socket,
        producer_uid: unsafe { libc::geteuid() },
        principal: "operator".into(),
        actor: "actor-1".into(),
        target: "coglet.one".into(),
        ticket: None,
        stop_operation_id: "e".repeat(32),
    }
}
fn reply(request: &Value, result: Value) -> Value {
    let mut v = request.clone();
    v.as_object_mut().unwrap().remove("params");
    v["ok"] = json!(true);
    v["daemon_instance"] = json!("1".repeat(64));
    v["result"] = result;
    v
}
fn revoked() -> Value {
    json!({"lease":"revoked","gate":"closed","in_flight_drained":true,
        "durable":"recorded","daemon_instance":"1".repeat(64)})
}
fn request(method: &str, b: &EmergencyBinding) -> Value {
    json!({"version":1,"method":method,"nonce":"n-1","principal":b.principal,
        "actor":b.actor,"target":b.target,"ticket":b.ticket,"params":{}})
}
fn check(v: &Value, b: &EmergencyBinding, method: &str, nonce: &str) -> Result<(), EmergencyError> {
    let bytes = serde_json::to_vec(v).unwrap();
    if method == "revoke_output_lease" {
        decode::<RevokeResult>(&bytes, b, method, nonce)
            .and_then(accept_revoke)
            .map(|_| ())
    } else {
        decode::<ReconcileResult>(&bytes, b, method, nonce)
            .and_then(|r| accept_reconcile(r, &b.stop_operation_id))
            .map(|_| ())
    }
}
#[test]
fn unchanged_shared_emergency_reply_vectors() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../../conformance/fixtures/hub0/local-producer/policy_local_replies.json"
    ))
    .unwrap();
    let mut counts = [0usize; 2];
    for v in vectors["vectors"].as_array().unwrap() {
        let req: Value = serde_json::from_str(v["request"].as_str().unwrap()).unwrap();
        let method = req["method"].as_str().unwrap();
        if !["revoke_output_lease", "reconcile_emergency_stop"].contains(&method) {
            continue;
        }
        let mut b = binding(PathBuf::from("/not-used"));
        b.principal = req["principal"].as_str().unwrap().into();
        b.actor = req["actor"].as_str().unwrap().into();
        b.target = req["target"].as_str().unwrap().into();
        b.ticket = req["ticket"].as_str().map(str::to_owned);
        if v["valid"] == true && v["reply"]["result"]["state"] == "stopped" {
            b.stop_operation_id = v["reply"]["result"]["operation_id"]
                .as_str()
                .unwrap()
                .into();
        }
        let accepted = check(&v["reply"], &b, method, req["nonce"].as_str().unwrap()).is_ok();
        assert_eq!(accepted, v["valid"] == true, "{}", v["name"]);
        counts[usize::from(accepted)] += 1;
    }
    assert_eq!(counts, [17, 8], "shared emergency subset inventory changed");
}
#[test]
fn exact_envelope_missing_duplicate_mistyped_and_cross_scope_fields_refused() {
    let b = binding(PathBuf::from("/not-used"));
    let method = "revoke_output_lease";
    let req = request(method, &b);
    let good = reply(&req, revoked());
    assert!(check(&good, &b, method, "n-1").is_ok());
    for key in good.as_object().unwrap().keys() {
        let mut bad = good.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(check(&bad, &b, method, "n-1").is_err(), "missing {key}");
    }
    for (pointer, value) in [
        ("/version", json!(1.0)),
        ("/version", json!(-1)),
        ("/ok", json!(false)),
        ("/method", json!("reconcile_emergency_stop")),
        ("/nonce", json!("other")),
        ("/principal", json!("other")),
        ("/actor", json!("other")),
        ("/target", json!("other")),
        ("/ticket", json!("other")),
        ("/daemon_instance", json!("A".repeat(64))),
        ("/result/in_flight_drained", json!(1)),
        ("/result/gate", json!({"closed":null})),
        ("/result/lease", json!({"revoked":null})),
        ("/result/durable", json!({"recorded":null})),
        ("/result/daemon_instance", json!("2".repeat(64))),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(
            check(&bad, &b, method, "n-1").is_err(),
            "accepted {pointer}"
        );
    }
    let raw = serde_json::to_string(&good).unwrap();
    for bad in [
        raw.replacen("\"ok\":true", "\"ok\":true,\"o\\u006b\":true", 1),
        raw.replacen(
            "\"gate\":\"closed\"",
            "\"gate\":\"closed\",\"gate\":\"closed\"",
            1,
        ),
        format!("{raw} {{}}"),
    ] {
        assert!(
            decode::<RevokeResult>(bad.as_bytes(), &b, method, "n-1").is_err(),
            "{bad}"
        );
    }
}
#[test]
fn explicit_failure_shapes_and_retryability_are_not_success() {
    let b = binding(PathBuf::from("/not-used"));
    for (code, retryable) in [
        ("invalid_argument", false),
        ("permission_denied", false),
        ("conflict", false),
        ("resource_exhausted", true),
        ("unavailable", true),
        ("unauthenticated", false),
    ] {
        for nonce in [Value::Null, json!("n-1")] {
            let good = json!({"version":1,"ok":false,"nonce":nonce,"error":{"code":code,"retryable":retryable}});
            let check_raw = |v: &Value| {
                decode::<RevokeResult>(
                    &serde_json::to_vec(v).unwrap(),
                    &b,
                    "revoke_output_lease",
                    "n-1",
                )
            };
            assert!(
                matches!(check_raw(&good),Err(EmergencyError::Refused{retryable:r,..}) if r==retryable)
            );
            let mut bad = good.clone();
            bad["error"]["code"] = json!({code:null});
            assert!(matches!(check_raw(&bad), Err(EmergencyError::InvalidReply)));
            let mut bad = good.clone();
            bad["error"]["retryable"] = json!(!retryable);
            assert!(matches!(check_raw(&bad), Err(EmergencyError::InvalidReply)));
            for key in ["version", "ok", "nonce", "error"] {
                let mut bad = good.clone();
                bad.as_object_mut().unwrap().remove(key);
                assert!(
                    matches!(check_raw(&bad), Err(EmergencyError::InvalidReply)),
                    "missing {key}"
                );
            }
            let mut bad = good.clone();
            bad["nonce"] = json!("other");
            assert!(matches!(check_raw(&bad), Err(EmergencyError::InvalidReply)));
        }
    }
}
#[test]
fn reconciliation_retains_none_and_requires_the_original_stop() {
    let b = binding(PathBuf::from("/not-used"));
    let method = "reconcile_emergency_stop";
    let req = request(method, &b);
    for (r, accepted) in [
        (json!({"state":"none"}), true),
        (
            json!({"state":"stopped","operation_id":b.stop_operation_id}),
            true,
        ),
        (
            json!({"state":"stopped","operation_id":"a".repeat(32)}),
            false,
        ),
        (
            json!({"state":"none","operation_id":b.stop_operation_id}),
            false,
        ),
        (json!({"state":"none","extra":true}), false),
    ] {
        assert_eq!(
            check(&reply(&req, r.clone()), &b, method, "n-1").is_ok(),
            accepted,
            "{r}"
        );
    }
}

fn fixture() -> (tempfile::TempDir, EmergencyClient) {
    // Keep sockaddr_un paths short regardless of the Kanban workspace prefix.
    // This is the owned TMPDIR, never the shared system temp directory.
    let dir = tempfile::Builder::new().prefix("ep-").tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let c = EmergencyClient::new(binding(dir.path().join("p"))).unwrap();
    (dir, c)
}
fn listen(path: &Path) -> UnixListener {
    let l = UnixListener::bind(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    l
}
async fn one(l: UnixListener, result: Value) -> Value {
    let (s, _) = l.accept().await.unwrap();
    let mut reader = BufReader::new(s);
    let mut bytes = Vec::new();
    reader.read_until(b'\n', &mut bytes).await.unwrap();
    let req: Value = serde_json::from_slice(&bytes).unwrap();
    let mut out = serde_json::to_vec(&reply(&req, result)).unwrap();
    out.push(b'\n');
    reader.get_mut().write_all(&out).await.unwrap();
    req
}
#[tokio::test]
async fn real_socket_consumer_uses_only_reserved_lane_and_preserves_pending_fence() {
    let (_d, c) = fixture();
    let ordinary = listen(&c.binding.socket);
    let emergency = listen(&reserved(&c.binding.socket));
    let mut r = revoked();
    r["durable"] = json!("pending");
    let task = tokio::spawn(one(emergency, r));
    let ack = c.revoke().await.unwrap();
    assert_eq!(ack.durability(), RevokeDurability::Pending);
    assert_eq!(ack.lease(), RevokedLease::Revoked);
    assert!(ack.in_flight_drained());
    assert_eq!(ack.daemon_instance(), "1".repeat(64));
    let req = task.await.unwrap();
    assert_eq!(req["method"], "revoke_output_lease");
    assert_eq!(req["params"], json!({}));
    assert_eq!(req["ticket"], Value::Null);
    assert!(
        tokio::time::timeout(Duration::from_millis(30), ordinary.accept())
            .await
            .is_err()
    );
    std::fs::remove_file(reserved(&c.binding.socket)).unwrap();
    assert!(c.revoke().await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), ordinary.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn ordinary_reconciliation_is_original_id_bound_and_none_is_not_stopped() {
    let (_d, c) = fixture();
    for result in [
        json!({"state":"none"}),
        json!({"state":"stopped","operation_id":c.binding.stop_operation_id}),
        json!({"state":"stopped","operation_id":"a".repeat(32)}),
    ] {
        let l = listen(&c.binding.socket);
        let expected = result.clone();
        let t = tokio::spawn(one(l, result));
        let got = c.reconcile_stop().await;
        if expected["state"] == "none" {
            assert_eq!(got.unwrap(), StopReconciliation::None);
        } else if expected["operation_id"] == c.binding.stop_operation_id {
            assert_eq!(
                got.unwrap(),
                StopReconciliation::Stopped {
                    operation_id: c.binding.stop_operation_id.clone()
                }
            );
        } else {
            assert!(matches!(got, Err(EmergencyError::InvalidReply)));
        }
        assert_eq!(t.await.unwrap()["method"], "reconcile_emergency_stop");
        std::fs::remove_file(&c.binding.socket).unwrap();
    }
}
#[tokio::test]
async fn socket_permissions_symlinks_and_peer_uid_fail_closed() {
    use std::os::unix::fs::symlink;
    let (d, c) = fixture();
    let p = reserved(&c.binding.socket);
    let l = listen(&p);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(matches!(
        c.revoke().await,
        Err(EmergencyError::UnsafeSocket)
    ));
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut b = c.binding.clone();
    b.producer_uid = b.producer_uid.wrapping_add(1);
    assert!(EmergencyClient::new(b).unwrap().revoke().await.is_err());
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        c.revoke().await,
        Err(EmergencyError::UnsafeSocket)
    ));
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_file(&p).unwrap();
    symlink(&c.binding.socket, &p).unwrap();
    assert!(matches!(
        c.revoke().await,
        Err(EmergencyError::UnsafeSocket)
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(30), l.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn oversized_truncated_invalid_utf8_and_non_line_replies_refused() {
    let (_d, c) = fixture();
    for out in [
        vec![b'x'; MAX_FRAME + 2],
        b"{}".to_vec(),
        b"\n".to_vec(),
        vec![255, b'\n'],
    ] {
        let p = reserved(&c.binding.socket);
        let l = listen(&p);
        let task = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let mut reader = BufReader::new(s);
            let mut req = String::new();
            reader.read_line(&mut req).await.unwrap();
            let _ = reader.get_mut().write_all(&out).await;
        });
        assert!(matches!(
            c.revoke().await,
            Err(EmergencyError::InvalidReply)
        ));
        task.await.unwrap();
        std::fs::remove_file(&p).unwrap();
    }
}
#[tokio::test]
async fn cancelled_blocking_probe_retains_driver_capacity_until_it_finishes() {
    let capacity = Arc::new(Semaphore::new(1));
    let permit = Arc::new(capacity.clone().try_acquire_owned().unwrap());
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let task = tokio::spawn(blocking_probe(permit, move || {
        entered.send(()).unwrap();
        blocked.recv().unwrap();
        Ok(())
    }));
    ready.await.unwrap();
    task.abort();
    let _ = task.await;
    assert!(
        capacity.clone().try_acquire_owned().is_err(),
        "cancelled waiter cannot orphan unbounded probes"
    );
    release.send(()).unwrap();
    let _permit = tokio::time::timeout(Duration::from_secs(2), capacity.acquire())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn independent_client_capacity_and_bounded_ambiguous_timeout() {
    let (_d, c) = fixture();
    let p = reserved(&c.binding.socket);
    let l = listen(&p);
    let permits = c.reconcile_capacity.acquire_many(4).await.unwrap();
    // Saturating the ordinary consumer cannot consume reserved client capacity.
    let t = tokio::spawn(one(l, revoked()));
    assert!(c.revoke().await.is_ok());
    t.await.unwrap();
    assert!(matches!(
        c.reconcile_stop().await,
        Err(EmergencyError::Capacity)
    ));
    drop(permits);
    let permits = c.revoke_capacity.acquire_many(4).await.unwrap();
    assert!(matches!(
        c.clone().revoke().await,
        Err(EmergencyError::Capacity)
    ));
    drop(permits);
    std::fs::remove_file(&p).unwrap();
    let l = listen(&p);
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let mut reader = BufReader::new(s);
        let mut req = String::new();
        reader.read_line(&mut req).await.unwrap();
        accepted_tx.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let c2 = c.clone();
    let revoke = tokio::spawn(async move { c2.revoke().await });
    accepted_rx.await.unwrap();
    assert!(matches!(
        revoke.await.unwrap(),
        Err(EmergencyError::Timeout)
    ));
    task.abort();
    let _ = task.await;
}
