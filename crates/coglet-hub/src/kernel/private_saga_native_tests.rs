//! Incremental actual WAMR guest + existing authenticated manage receiver proof.
//! Not the seven ADR aggregates, paired wire qualification or production daemon.
use super::*;

pub(super) const METHODS: &[&str] = &[
    "manage.read",
    "hub.status",
    "manage.tail_log",
    "manage.pause",
    "manage.step",
    "hub.receipt",
];

pub(super) fn pin_guest(setup: &mut Value, marker: &str) {
    setup["manifest"]["required_capabilities"] = json!([]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    // Finite real computation makes the original queued receipt observable while
    // the existing detached executor runs. There is no fabricated terminal or
    // replaced Engine. WASI writes are the only producer of these output files.
    let wat = format!(
        r#"(module
      (import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 0) "private-derived") (data (i32.const 128) "{marker}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
      (func $output (param $dir i32)
        i32.const 64 i32.const 128 i32.store
        i32.const 68 i32.const {len} i32.store
        local.get $dir i32.const 0 i32.const 0 i32.const 15 i32.const 1
        i64.const 64 i64.const 0 i32.const 1 i32.const 80 call $open
        if unreachable end
        i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $write
        if unreachable end)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) (local $n i32)
        i32.const 4000000 local.set $n
        (loop $busy local.get $n i32.const 1 i32.sub local.tee $n br_if $busy)
        i32.const 4 call $output
        i32.const 5 call $output
        i32.const 0))"#,
        len = marker.len()
    );
    let wasm = wat::parse_str(&wat).unwrap();
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance: Value = coglet_types_current::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["version"] = json!("2.0");
    provenance.as_object_mut().unwrap().remove("source_commit");
    provenance["source_tree"] = json!(coglet_runtime::digest(wat.as_bytes()));
    provenance["original_sha256"] = json!(coglet_runtime::digest(&wasm));
    provenance["rewritten_sha256"] = json!(coglet_runtime::digest(&wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(coglet_runtime::cbor(&provenance).unwrap()));
    setup["manifest"]["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    setup["manifest"]["budgets"]["compute"] = json!(100_000_000);
    setup["manifest"]["budgets"]["wall_time_us"] = json!(5_000_000);
    setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();
    setup["initial_files"]["/code/manifest.json"] =
        json!(hex::encode(serde_json::to_vec(&setup["manifest"]).unwrap()));
    // Poison the MockEngine fixture: accidentally using it must not satisfy the
    // native output/hash/compute assertions below.
    setup["guest_script"]["writes"] = json!({PRIVATE_PATH:hex::encode("NOT NATIVE")});
}
fn receipt(host: &Host, actor: &str, operation: &Value) -> Value {
    let mut req = request(host, "hub.receipt", actor, 1000);
    req["params"] = json!({"operation_id":operation});
    req
}
async fn step(
    link: &Link,
    host: &Host,
    actor: &str,
    foreign: &str,
    source: &str,
    epoch: u64,
) -> (Value, Value) {
    let pause = link
        .session
        .request(request(host, "manage.pause", actor, 1001))
        .await
        .unwrap();
    assert_eq!(pause["result"]["state"], "applied", "{pause}");
    let req = request(host, "manage.step", actor, 1002);
    let operation = req["correlation_id"].clone();
    let session = link.session.clone();
    let mut run = tokio::spawn(async move { session.request(req).await.unwrap() });
    let service = host.handler.share_service(&host.target).unwrap();
    let wal_bytes = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(locked) = service.try_lock() {
                if locked.has_unresolved_attempt() {
                    // Read the actual committed WAL under its runtime state
                    // lock. Decode a byte-identical disposable snapshot below;
                    // no live WAL is edited, reopened or repaired by this oracle.
                    break std::fs::read(
                        host.config
                            .wal_root
                            .join(coglet_runtime::digest(host.target.as_bytes()))
                            .join("state.wal"),
                    )
                    .unwrap();
                }
            }
            if run.is_finished() {
                let locked = service.lock().unwrap();
                let raw = std::fs::read(host.config.wal_root.join(coglet_runtime::digest(host.target.as_bytes())).join("state.wal")).unwrap();
                let scratch = tempfile::tempdir().unwrap();
                let path = scratch.path().join("snapshot.wal");
                std::fs::write(&path, raw).unwrap();
                let saved = coglet_runtime::DurableStore::open(&path).unwrap();
                let detail = saved.state().unwrap()["receiver"].clone();
                eprintln!("early step receiver state: {detail}; record count: {}", locked.records().len());
                drop(locked);
                panic!("must observe original admitted native attempt before completion; actual reply: {}", (&mut run).await.unwrap());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let snapshot = tempfile::tempdir().unwrap();
    let path = snapshot.path().join("state.wal");
    std::fs::write(&path, &wal_bytes).unwrap();
    let store = coglet_runtime::DurableStore::open(&path).unwrap();
    let state = store.state().unwrap();
    let original = &state["receiver"]["operations"][operation.as_str().unwrap()];
    assert_eq!(original["receipt"]["operation_id"], operation);
    assert_eq!(original["receipt"]["state"], "queued");
    assert_eq!(original["request"]["method"], "manage.step");
    assert_eq!(original["request"]["context"]["actor"], actor);
    assert_eq!(state["receiver"]["active_step"], operation);
    assert_eq!(state["private_step_provenance"]["0"]["tainted"], false);
    assert_eq!(
        state["private_step_provenance"]["0"]["sources"],
        json!([{
            "source":source,"owner":host.target,"ownership_epoch":epoch,"kind":"speech.start"
        }]),
        "classification must already be durable BEFORE the native guest returns"
    );
    assert_eq!(
        std::fs::read(path).unwrap(),
        wal_bytes,
        "snapshot decoder must not repair/truncate custody"
    );
    // The receiver does not export unclassified queued step details. The exact
    // queued state above is trusted-local WAL evidence, not a wire positive.
    denial(
        &link
            .session
            .request(receipt(host, foreign, &operation))
            .await
            .unwrap(),
    );
    let terminal = run.await.unwrap();
    if terminal.get("error").is_some() {
        eprintln!(
            "native fixture terminal denied; actual journals: {}",
            json!(service.lock().unwrap().records())
        );
    }
    assert_eq!(
        terminal["result"]["receipt"]["operation_id"], operation,
        "{terminal}"
    );
    assert_eq!(
        terminal["result"]["receipt"]["state"], "applied",
        "{terminal}"
    );
    let service = host.handler.share_service(&host.target).unwrap();
    {
        let locked = service.lock().unwrap();
        assert_eq!(locked.records().len(), 1);
        let record = &locked.records()[0];
        assert_eq!(record["status"], "committed", "{record}");
        assert!(
            record["usage"]["compute"].as_u64().unwrap() > 1_000_000,
            "{record}"
        );
        let wasm = hex::decode(
            host.setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(record["code_hash"], coglet_runtime::digest(&wasm));
        assert!(
            record["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["source"] == source && e["kind"] == "speech.start"),
            "{record}"
        );
    }
    let got = link
        .session
        .request(receipt(host, actor, &operation))
        .await
        .unwrap();
    assert_eq!(got["result"], terminal["result"]["receipt"]);
    denial(
        &link
            .session
            .request(receipt(host, foreign, &operation))
            .await
            .unwrap(),
    );
    let mut foreign_request = request(host, "manage.step", foreign, 1003);
    foreign_request["correlation_id"] = operation.clone();
    let foreign_step = link.session.request(foreign_request).await.unwrap();
    denial(&foreign_step);
    assert_eq!(
        service.lock().unwrap().records().len(),
        1,
        "denied step cannot execute another guest"
    );
    (operation, terminal)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_native_guest_step_receipt_owner_only_transfer_and_reopen() {
    let mut fx = Fx::new();
    fx.hub = key(71);
    fx.dev_a = key(72);
    fx.dev_b = key(73);
    let kernel = fx.open();
    let mut a = fx.reg_a();
    a.delegation = delegation_methods(&fx, &fx.a, &fx.dev_a, METHODS);
    let mut b = fx.reg_b();
    b.delegation = delegation_methods(&fx, &fx.b, &fx.dev_b, METHODS);
    kernel.register(a).await.unwrap();
    kernel.register(b).await.unwrap();
    let (alice, bob, subscriber) = (cog(&key(21)), cog(&key(22)), cog(&key(23)));
    let actors = [alice.clone(), bob.clone(), subscriber.clone()];
    let old = Host::with_native(&fx, &fx.a, &fx.dev_a, &actors, true);
    let new = Host::with_native(&fx, &fx.b, &fx.dev_b, &actors, true);
    old.handler
        .provision_private_owner(
            &old.target,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([alice.clone()]),
        )
        .await
        .unwrap();
    new.handler
        .provision_private_observer(&new.target, &fx.source, 1)
        .await
        .unwrap();
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    // Pause before public adapter admission, so the ordinary runtime tick cannot
    // consume this private wake instead of the requested single step.
    assert_eq!(
        old_link
            .session
            .request(request(&old, "manage.pause", &alice, 1004))
            .await
            .unwrap()["result"]["state"],
        "applied"
    );
    let adapter = old.admit_private(&fx);
    let (operation, terminal) = step(&old_link, &old, &alice, &bob, &fx.source, 1).await;
    let step_no = terminal["result"]["receipt"]["step"].as_u64().unwrap();
    positive(&old_link, &old, &alice, step_no).await;
    all_denied(&old_link, &old, &subscriber).await;
    denial(
        &old_link
            .session
            .request(receipt(&old, &subscriber, &operation))
            .await
            .unwrap(),
    );
    let before = old
        .handler
        .share_service(&old.target)
        .unwrap()
        .lock()
        .unwrap()
        .records()
        .to_vec();
    let prep = kernel
        .prepare_private_transfer(
            "admin",
            fx.req(1060, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    let mut acks = vec![];
    for host in [&old, &new] {
        host.handler.pin_private_transfer(&prep).await.unwrap();
        acks.push(
            host.handler
                .prepare_private_transfer(&prep, &host.key)
                .await
                .unwrap(),
        );
    }
    let cert = kernel
        .commit_private_transfer("admin", &id(1060), &acks, &fx.hub)
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
        let authority = Connection::open(host.root.path().join("authority.db")).unwrap();
        assert_eq!(
            count(&authority, "SELECT count(*) FROM proto_grants"),
            METHODS.len() as i64
        );
    }
    all_denied(&old_link, &old, &alice).await;
    denial(
        &old_link
            .session
            .request(receipt(&old, &alice, &operation))
            .await
            .unwrap(),
    );
    // Valid peer/method/delegation does not bind the new actor or grant a lease.
    denial(
        &new_link
            .session
            .request(request(&new, "manage.read", &bob, 1005))
            .await
            .unwrap(),
    );
    new.handler
        .bind_private_actor(&new.target, &fx.source, 2, &bob)
        .await
        .unwrap();
    let probe = SurfaceSession::with_service(
        SurfaceBinding::new(fx.source.clone(), vec![new.target.clone()]).unwrap(),
        new.handler.share_service(&new.target).unwrap(),
    )
    .unwrap();
    assert_eq!(probe.grant_epoch(), 0);
    drop(probe);
    assert!(
        new.handler
            .bind_private_actor(&new.target, &fx.source, 1, &alice)
            .await
            .is_err()
    );
    assert_eq!(
        new_link
            .session
            .request(request(&new, "manage.pause", &bob, 1006))
            .await
            .unwrap()["result"]["state"],
        "applied"
    );
    let new_adapter = new.admit_private(&fx);
    let (new_operation, new_terminal) = step(&new_link, &new, &bob, &alice, &fx.source, 2).await;
    let new_step = new_terminal["result"]["receipt"]["step"].as_u64().unwrap();
    positive(&new_link, &new, &bob, new_step).await;
    all_denied(&new_link, &new, &subscriber).await;
    // Actor B cannot retrieve A's original operation through its new target.
    denial(
        &new_link
            .session
            .request(receipt(&new, &bob, &operation))
            .await
            .unwrap(),
    );
    drop(adapter);
    drop(new_adapter);
    old_link.close().await;
    new_link.close().await;
    let old = old.reopen(&fx.source).await;
    let new = new.reopen(&fx.source).await;
    assert_eq!(
        old.handler
            .share_service(&old.target)
            .unwrap()
            .lock()
            .unwrap()
            .records(),
        before
    );
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    all_denied(&old_link, &old, &alice).await;
    denial(
        &old_link
            .session
            .request(receipt(&old, &alice, &operation))
            .await
            .unwrap(),
    );
    positive(&new_link, &new, &bob, new_step).await;
    assert_eq!(
        new_link
            .session
            .request(receipt(&new, &bob, &new_operation))
            .await
            .unwrap()["result"],
        new_terminal["result"]["receipt"]
    );
    denial(
        &new_link
            .session
            .request(receipt(&new, &subscriber, &new_operation))
            .await
            .unwrap(),
    );
    old_link.close().await;
    new_link.close().await;
}
