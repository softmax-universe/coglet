// Actual WAMR emission -> original runtime -> inherited control bytes.
use super::*;
use coglet_runtime::{NativeEngine, cbor, digest};
use serde_json::{Value, json};

#[test]
fn work_origin_control_real_emission_exact_pin_refusal_and_original_wal_reopen() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["required_capabilities"] = json!(["intent.request"]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["inputs"]["grants"] = json!(["intent.request"]);
    let action = json!({"id":"1".repeat(32),"coglet":setup["manifest"]["id"],
        "capability":"intent.request","args":{"request":"2".repeat(32),
        "owner":setup["manifest"]["id"],"executor":format!("coglet:{}","b".repeat(64)),
        "turn":"3".repeat(32),"call":"4".repeat(32),"epoch":16,
        "deadline":20_000_000,"kind":"remember","text":"synthetic custody marker"},
        "deadline":20_000_000,"correlation_id":"5".repeat(32)});
    let raw = cbor(&action).unwrap();
    let pin = digest(&raw);
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    let code = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
        (memory (export "memory") 1 2) (data (i32.const 0) "{escaped}")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            i32.const 0 i32.const {} call $emit))"#,
        raw.len()
    ))
    .unwrap();
    let mut provenance: Value = coglet_types::decode_profile(
        &hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap()
    .deserialized()
    .unwrap();
    provenance["rewritten_sha256"] = json!(digest(&code));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
    let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000,
        "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
    setup["manifest"]["budgets"] = budgets.clone();
    setup["inputs"]["budgets"] = budgets.clone();
    let catalog = TrustedExtensionCatalog::from_pinned_bytes(
        include_bytes!("../../../../../spec/catalogs/intent.catalog.v1.json"),
        "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
    )
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let wal = root.path().join("native.wal");
    let mut runtime =
        RuntimeService::open_with_catalog(&wal, &setup, 128, catalog.clone()).unwrap();
    runtime.supervised_now().unwrap();
    let mut engine = NativeEngine::new(code, &budgets, 16 * 1024 * 1024, 256 * 1024).unwrap();
    runtime
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let result = runtime
        .run_next(&setup["inputs"], &mut engine)
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(result["journal"]["actions"], json!([action]));
    assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
    let sample = runtime
        .supervised_work_request_pin(&"1".repeat(32), &pin)
        .unwrap();
    let original_instance = sample.instance().to_owned();
    let original_anchor = sample.anchor().to_owned();
    let service = Arc::new(Mutex::new(runtime));
    let before = std::fs::read(&wal).unwrap();
    let (mut app, mut control) = UnixStream::pair().unwrap();
    control.set_nonblocking(true).unwrap();
    app.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let server_service = service.clone();
    let server = thread::spawn(move || {
        supervise(
            &mut control,
            |_| panic!("must not attach"),
            || panic!("must not query startup clock"),
            |id, pin, kind| sample_work(&server_service, id, pin, kind),
        )
    });
    let query = |app: &mut UnixStream, pin: &str| {
        let payload = format!("W{}{pin}", "1".repeat(32));
        app.write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        // Exercise fragmented command retention, not just a complete parser frame.
        for bytes in payload.as_bytes().chunks(7) {
            app.write_all(bytes).unwrap();
        }
    };
    query(&mut app, &pin);
    let mut response = [0; 177];
    app.read_exact(&mut response).unwrap();
    assert_eq!(response[0], b'W');
    assert_eq!(&response[1..33], "1".repeat(32).as_bytes());
    assert_eq!(&response[33..97], pin.as_bytes());
    assert_eq!(hex::encode(&response[97..129]), original_anchor);
    assert_eq!(hex::encode(&response[129..161]), original_instance);
    let observed = u64::from_be_bytes(response[161..169].try_into().unwrap());
    assert!(observed >= sample.logical_us() && observed < 20_000_000);
    query(&mut app, &"f".repeat(64));
    let mut refusal = [0];
    app.read_exact(&mut refusal).unwrap();
    assert_eq!(refusal, [b'R']);
    query(&mut app, &pin);
    app.read_exact(&mut response).unwrap();
    // A real Surface delivery translates only the outer deadline. The binding
    // lookup must resolve the original ABI emission rather than hash that
    // translated action as if it were the original journal action.
    let mut delivered = action.clone();
    delivered["deadline"] = json!(77_000_000);
    let binding_pin = RuntimeService::work_request_binding_pin(&delivered).unwrap();
    let payload = format!("T{}{binding_pin}", "2".repeat(32));
    app.write_all(&(payload.len() as u32).to_be_bytes())
        .unwrap();
    for part in payload.as_bytes().chunks(3) {
        app.write_all(part).unwrap();
    }
    app.read_exact(&mut response).unwrap();
    assert_eq!(response[0], b'T');
    assert_eq!(&response[1..33], "2".repeat(32).as_bytes());
    assert_eq!(&response[33..97], binding_pin.as_bytes());
    assert_eq!(hex::encode(&response[97..129]), original_anchor);
    assert_eq!(hex::encode(&response[129..161]), original_instance);
    drop(app);
    server.join().unwrap().unwrap();
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    drop(service);
    let mut reopened = RuntimeService::open_with_catalog(&wal, &setup, 128, catalog).unwrap();
    reopened.supervised_now().unwrap();
    assert!(
        reopened
            .supervised_work_request_pin(&"1".repeat(32), &pin)
            .is_err()
    );
    let mutex = Mutex::new(reopened);
    assert_eq!(
        sample_work(&mutex, &"1".repeat(32), &pin, WorkPinKind::Action).unwrap(),
        Some(vec![b'R'])
    );
    assert_eq!(
        sample_work(&mutex, &"2".repeat(32), &binding_pin, WorkPinKind::Binding).unwrap(),
        Some(vec![b'R'])
    );
    assert_eq!(std::fs::read(&wal).unwrap(), before);
}

#[test]
fn work_origin_control_busy_wait_preserves_disable_and_parent_eof() {
    for disable in [false, true] {
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let (seen, busy) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let mut seen = Some(seen);
            supervise(
                &mut runtime,
                |_| panic!("unexpected attach"),
                || panic!("unexpected clock"),
                |_, _, _| {
                    if let Some(seen) = seen.take() {
                        seen.send(()).unwrap();
                    }
                    Ok(None)
                },
            )
        });
        let request = format!("W{}{}", "1".repeat(32), "2".repeat(64));
        app.write_all(&(request.len() as u32).to_be_bytes())
            .unwrap();
        app.write_all(request.as_bytes()).unwrap();
        busy.recv_timeout(Duration::from_secs(1)).unwrap();
        if disable {
            app.write_all(&[0, 0, 0, 1, b'D']).unwrap();
            let mut response = [0];
            app.read_exact(&mut response).unwrap();
            assert_eq!(response, [DISABLED]);
        }
        drop(app);
        server.join().unwrap().unwrap();
    }
}
