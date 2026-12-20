//! Actual native logging setup is explicit admin control, NOT attach behavior.
//! Runtime handler + local reference Service, not daemon restart qualification.
use super::*;
pub const ATTACH_WAT: &str = r#"(module
 (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
 (memory (export "memory") 1 2)
 (data (i32.const 32) "attach\0a")
 (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
 (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
  (i32.store (i32.const 16) (i32.const 32))
  (i32.store (i32.const 20) (i32.const 7))
  (drop (call $write (i32.const 2) (i32.const 16) (i32.const 1) (i32.const 24)))
  (drop (call $write (i32.const 1) (i32.const 16) (i32.const 1) (i32.const 24)))
  i32.const 0))"#;

pub async fn qualify_attach(
    root: &Path,
    device: iroh::EndpointId,
    target: &str,

    session: &Session,
    handler: &DeviceHandler,
    actor: &str,
    historical: bool,
) {
    let admin = |id: u8, method: &str| {
        json!({"method":method,"target":target,
        "correlation_id":format!("{id:02x}").repeat(16),"timeout_ms":10000,
        "context":{"actor":actor},"params":{}})
    };
    let paused = session.request(admin(0x40, "manage.pause")).await.unwrap();
    assert_eq!(paused["result"]["state"], "applied", "{paused}");
    let stepped = session.request(admin(0x41, "manage.step")).await.unwrap();
    assert!(stepped.get("error").is_none(), "{stepped}");
    assert_eq!(
        stepped["result"]["receipt"]["state"], "applied",
        "native step must settle successfully: {stepped}"
    );
    let runtime = handler.share_service(target).unwrap();
    let snapshot = || {
        let locked = runtime.lock().unwrap();
        (
            locked.records().to_vec(),
            locked.log_highwater(),
            locked.queued(),
        )
    };
    let before = snapshot();
    let record = before.0.last().unwrap();
    assert_eq!(record["status"], "committed", "{record}");
    assert!(
        record["usage"]["compute"].as_u64().unwrap() > 0,
        "real Wasm"
    );
    let expected = runtime.lock().unwrap().read_log(0, 65536).unwrap();
    assert!(!expected.is_empty(), "actual WASI stdout log bytes");
    let entries: Vec<Value> = expected
        .split_inclusive(|b| *b == b'\n')
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["path"], "/logs/stderr");
    let entry = &entries[1];
    assert_eq!(
        entry["path"], "/logs/stdout",
        "most recent path is authorized"
    );
    assert_eq!(
        hex::decode(entry["hex"].as_str().unwrap()).unwrap(),
        b"attach\n"
    );
    let args = |op: &str, id: u8, path: &str, offset: u64| {
        let mut args = vec![
            "attach".into(),
            op.into(),
            "--operator-socket".into(),
            root.join("operator.sock").to_str().unwrap().into(),
            "--operation-id".into(),
            format!("{id:02x}").repeat(16),
            "--device".into(),
            device.to_string(),
            "--target".into(),
            target.into(),
            "--timeout-ms".into(),
            if id == 0x47 {
                "200".into()
            } else {
                "5000".into()
            },
        ];
        if op == "read" {
            args.extend(["--path".into(), path.into()]);
        } else {
            args.extend(["--from-offset".into(), offset.to_string()]);
        }
        args
    };
    let read_args = args("read", 0x42, "/logs/stdout", 0);
    let first = result(cli(read_args.clone()).await);
    assert_eq!(
        first["result"]["text"].as_str().unwrap().as_bytes(),
        b"attach\n"
    );
    assert_eq!(
        result(cli(read_args.clone()).await),
        first,
        "original read retained"
    );
    let tail_args = args("tail", 0x43, "", 0);
    if historical {
        let denied = cli(tail_args).await;
        assert!(!denied.status.success());
        let denied: Value = serde_json::from_slice(&denied.stdout).unwrap();
        assert_eq!(
            denied["receipt"]["state"], "failed",
            "router admits, actual runtime denies historical stderr: {denied}"
        );
        assert_eq!(denied["error"]["code"], "permission_denied");
        assert!(denied["result"].is_null());
        assert_eq!(snapshot(), before);
        return;
    }
    let tail = result(cli(tail_args.clone()).await);
    assert_eq!(
        hex::decode(tail["result"]["hex"].as_str().unwrap()).unwrap(),
        expected
    );
    assert_eq!(tail["result"]["next_offset"], before.1);
    assert_eq!(
        result(cli(tail_args.clone()).await),
        tail,
        "original tail retained"
    );
    let denied = cli(args("read", 0x44, "/data/private", 0)).await;
    assert!(!denied.status.success());
    let denied: Value = serde_json::from_slice(&denied.stdout).unwrap();
    assert_eq!(denied["error"]["code"], "permission_denied");
    assert!(denied["result"].is_null());
    assert_eq!(
        snapshot(),
        before,
        "attach adds no guest step, event, queue entry or log bytes"
    );
    // A real runtime highwater wait is finite. Remaining milliseconds are rounded
    // down: terminal empty success before the local deadline is legal, otherwise
    // local expiry wins. This is not a forced-cancellation schedule.
    let waiting = args("tail", 0x47, "", before.1);
    let failed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let out = cli(waiting.clone()).await;
            let response: Value = serde_json::from_slice(&out.stdout).unwrap();
            if response["receipt"]["state"] != "queued" {
                break response;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("finite original tail terminalizes");
    if failed["receipt"]["state"] == "applied" {
        assert_eq!(failed["result"], json!({"hex":"","next_offset":before.1}));
    } else {
        assert_eq!(failed["receipt"]["state"], "failed", "{failed}");
        assert_eq!(failed["error"]["code"], "deadline_exceeded", "{failed}");
        assert!(failed["result"].is_null());
    }
    assert_eq!(snapshot(), before);
    // The next real native step is explicit setup; old IDs must NOT resample it.
    let stepped = session.request(admin(0x45, "manage.step")).await.unwrap();
    assert!(stepped.get("error").is_none(), "{stepped}");
    assert_eq!(
        stepped["result"]["receipt"]["state"], "applied",
        "native step must settle successfully: {stepped}"
    );
    assert_eq!(result(cli(tail_args).await), tail);
    assert_eq!(result(cli(read_args).await), first);
    let next = result(cli(args("tail", 0x46, "", before.1)).await);
    let after = snapshot();
    assert_eq!(
        after.0.last().unwrap()["status"],
        "committed",
        "later native step record: {}",
        after.0.last().unwrap()
    );
    let second = runtime.lock().unwrap().read_log(before.1, 65536).unwrap();
    assert!(
        !second.is_empty(),
        "later step response={stepped}; record={}",
        after.0.last().unwrap()
    );
    assert_eq!(
        hex::decode(next["result"]["hex"].as_str().unwrap()).unwrap(),
        second
    );
    assert_eq!(
        next["result"]["next_offset"],
        runtime.lock().unwrap().log_highwater()
    );
}
