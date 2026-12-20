use super::*;
use coglet_types::work_clock::PROJECTION_PATH as CLOCK_PATH;
use serde_json::json;
use std::collections::BTreeMap;
#[cfg(feature = "native-engine")]
#[test]
fn work_clock_real_wamr_wasi_is_read_only_and_alias_safe() {
    use crate::{Engine, NativeEngine, StepHost};
    let path = "runtime/work-clock.json";
    let alias = "runtime/work-clock.json/child";
    let mut body = String::new();
    // Every attempted mutable open must return NOTCAPABLE, including when absent.
    for (ptr, len) in [(0, path.len()), (64, alias.len()), (128, "runtime".len())] {
        for (oflags, rights, fdflags) in [(0, 64, 0), (1, 64, 0), (8, 64, 0), (0, 64, 1)] {
            body.push_str(&format!("i32.const 4 i32.const 0 i32.const {ptr} i32.const {len} i32.const {oflags} i64.const {rights} i64.const 0 i32.const {fdflags} i32.const 256 call $open i32.const 76 i32.ne if unreachable end\n"));
        }
        body.push_str(&format!("i32.const 4 i32.const {ptr} i32.const {len} call $unlink i32.const 76 i32.ne if unreachable end\n"));
        body.push_str(&format!("i32.const 4 i32.const 192 i32.const 5 i32.const 4 i32.const {ptr} i32.const {len} call $rename i32.const 76 i32.ne if unreachable end\n"));
        body.push_str(&format!("i32.const 4 i32.const {ptr} i32.const {len} i32.const 4 i32.const 192 i32.const 5 call $rename i32.const 76 i32.ne if unreachable end\n"));
    }
    // Positive mutable data control: the reserved path must not disable the mount.
    body.push_str("i32.const 4 i32.const 0 i32.const 192 i32.const 5 i32.const 1 i64.const 64 i64.const 0 i32.const 0 i32.const 256 call $open if unreachable end\n");
    for present in [false, true] {
        let read = if present {
            // Read-only open succeeds; writes, positional writes and truncation on
            // that descriptor remain denied. Actual read sees the projection bytes.
            format!(
                r#"
 i32.const 4 i32.const 0 i32.const 0 i32.const {} i32.const 0 i64.const 2 i64.const 0 i32.const 0 i32.const 256 call $open if unreachable end
 i32.const 272 i32.const 320 i32.store i32.const 276 i32.const 1 i32.store
 i32.const 256 i32.load i32.const 272 i32.const 1 i32.const 288 call $read if unreachable end
 i32.const 320 i32.load8_u i32.const 123 i32.ne if unreachable end
 i32.const 256 i32.load i32.const 272 i32.const 1 i32.const 288 call $write i32.const 76 i32.ne if unreachable end
 i32.const 256 i32.load i32.const 272 i32.const 1 i64.const 0 i32.const 288 call $pwrite i32.const 76 i32.ne if unreachable end
 i32.const 256 i32.load i64.const 0 call $size i32.const 76 i32.ne if unreachable end
"#,
                path.len()
            )
        } else {
            String::new()
        };
        let code=wat::parse_str(format!(r#"(module
(import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "path_unlink_file" (func $unlink (param i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "path_rename" (func $rename (param i32 i32 i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_pwrite" (func $pwrite (param i32 i32 i32 i64 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_filestat_set_size" (func $size (param i32 i64) (result i32)))
(memory (export "memory") 1 2)
(data (i32.const 0) "{path}") (data (i32.const 64) "{alias}")
(data (i32.const 128) "runtime") (data (i32.const 192) "state")
(func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
(func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body} {read} i32.const 0))"#)).unwrap();
        let mut files = BTreeMap::from([("/code/bin/step.wasm".into(), hex::encode(&code))]);
        if present {
            files.insert(
                CLOCK_PATH.into(),
                change()["after"].as_str().unwrap().into(),
            );
        }
        let before = files.get(CLOCK_PATH).cloned();
        let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":100_000_000,
                "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
        let inputs = json!({"budgets":budgets,"events":[{"source":mapping()["executor"],"kind":"runtime.timer","seq":1,"logical_time":1,"payload":{},"correlation_id":null}],
                "step":0,"logical_time":1,"seed":7,"coglet":mapping()["executor"],"grants":[]});
        let mut host = StepHost::new(
            Snapshot::new(files).unwrap(),
            Default::default(),
            &inputs,
            Default::default(),
        );
        let mut engine = NativeEngine::new(code, &budgets, 8_388_608, 65_536).unwrap();
        engine.admit(&inputs, &host).unwrap();
        let report = engine.execute(&inputs, &mut host).unwrap();
        assert!(
            report.failure.is_none(),
            "present={present}: {:?}",
            report.failure
        );
        assert_eq!(host.files.files().get(CLOCK_PATH), before.as_ref());
        assert!(host.files.files().contains_key("/data/state"));
    }
}

fn fixture() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}
#[test]
fn work_clock_trace_round_trip_preserves_runtime_method_without_live_evidence() {
    use crate::{MockEngine, Runtime};
    let send = fixture();
    let mut c = change();
    c["actor"] = send["manifest"]["id"].clone();
    c["target"] = send["manifest"]["id"].clone();
    let mut p = projection(1);
    for key in ["origin", "owner"] {
        p["requests"][format!("{:032x}", 1)]["mapping"][key] =
            json!(format!("coglet:{}", "3".repeat(64)));
    }
    p["requests"][format!("{:032x}", 1)]["body"]["owner"] =
        json!(format!("coglet:{}", "3".repeat(64)));
    p["requests"][format!("{:032x}", 1)]["body"]["executor"] = send["manifest"]["id"].clone();
    p["requests"][format!("{:032x}", 1)]["mapping"]["executor"] = send["manifest"]["id"].clone();
    c["after"] = json!(hex::encode(serde_json::to_vec(&p).unwrap()));
    for trailing in [false, true] {
        let mut runtime = Runtime::from_fixture(&send).unwrap();
        let original = runtime.export_trace(&send["inputs"]["trace_id"]).unwrap();
        let mut inputs = send["inputs"].clone();
        inputs["boundary"] = json!([c]);
        let record = if trailing {
            runtime
                .seal_boundary(&inputs["trace_id"], 20, &[c.clone()])
                .unwrap()
        } else {
            runtime
                .step(&inputs, &mut MockEngine::new(send["guest_script"].clone()))
                .unwrap()["journal"]
                .clone()
        };
        assert_eq!(record["boundary"][0]["method"], "runtime.work_clock");
        let trace = runtime.export_trace(&inputs["trace_id"]).unwrap();
        for pin in ["code_hash", "manifest_hash", "manifest"] {
            assert_eq!(trace[pin], original[pin]);
        }
        let imported = Runtime::import_trace(&trace).unwrap();
        assert_eq!(imported.export_trace(&inputs["trace_id"]).unwrap(), trace);
        let mut replay = Runtime::from_fixture(&send).unwrap();
        let hashes = replay
            .replay(
                runtime.records(),
                &mut MockEngine::new(send["guest_script"].clone()),
            )
            .unwrap();
        assert_eq!(hashes, vec![record["output_hash"].as_str().unwrap()]);
        let mut bad = trace.clone();
        let record = if trailing {
            &mut bad["trailing_boundary"]
        } else {
            &mut bad["records"][0]
        };
        record["boundary"][0]["method"] = json!("manage.write");
        record["boundary"][0]["actor"] = json!(format!("hub:{}", "a".repeat(64)));
        assert!(Runtime::import_trace(&bad).is_err());
    }
}

fn mapping() -> Value {
    json!({"origin_router":format!("hub:{}", "a".repeat(64)),
            "executor_router":format!("hub:{}", "b".repeat(64)),
            "origin":format!("coglet:{}", "1".repeat(64)),
            "owner":format!("coglet:{}", "1".repeat(64)),
            "executor":format!("coglet:{}", "2".repeat(64)),
            "origin_anchor":"c".repeat(64),"executor_anchor":"d".repeat(64),
            "peer_epoch":"e".repeat(32),"work_epoch":1,
            "origin_sample":100,"executor_before":200,"executor_after":210,
            "valid_until":30_000_200})
}
fn change() -> Value {
    let m = projection(1);
    json!({"actor":mapping()["executor"],"target":mapping()["executor"],"ticket":null,
            "audit_id":format!("{:032x}",1),"method":"runtime.work_clock","path":CLOCK_PATH,
            "before":null,"after":hex::encode(serde_json::to_vec(&m).unwrap())})
}
fn apply(files: &Snapshot, c: &Value) -> Result<Snapshot> {
    apply_with_profile(files, c, &mapping()["executor"], Default::default())
}

fn projection(id: u64) -> Value {
    let m = mapping();
    json!({"requests":{format!("{id:032x}"):{"mapping":m,"correlation":"9".repeat(32),
        "body":{"request":format!("{id:032x}"),"owner":m["owner"],"executor":m["executor"],
        "turn":"3".repeat(32),"call":"4".repeat(32),"epoch":1,"deadline":150,
        "kind":"remember","text":"synthetic bounded projection"}}}})
}
fn encoded(value: &Value) -> Value {
    json!(hex::encode(serde_json::to_vec(value).unwrap()))
}
#[test]
fn request_clock_boundary_append_only_exact_owner_no_renewal() {
    assert_eq!(CLOCK_PATH, coglet_fs::WORK_CLOCK);
    let empty = Snapshot::new(BTreeMap::new()).unwrap();
    let c = change();
    let first = apply(&empty, &c).unwrap();
    assert!(apply(&first, &c).is_err());
    let mut next = projection(2);
    next["requests"]
        .as_object_mut()
        .unwrap()
        .extend(projection(1)["requests"].as_object().unwrap().clone());
    let mut append = c.clone();
    append["audit_id"] = json!(format!("{:032x}", 2));
    append["before"] = c["after"].clone();
    append["after"] = encoded(&next);
    let second = apply(&first, &append).unwrap();
    assert_ne!(second.tree_hash().unwrap(), first.tree_hash().unwrap());
    for field in [
        "peer_epoch",
        "origin_anchor",
        "executor_anchor",
        "valid_until",
    ] {
        let mut bad = next.clone();
        bad["requests"][format!("{:032x}", 1)]["mapping"][field] = if field == "valid_until" {
            json!(30_000_199)
        } else {
            json!("f".repeat(if field == "peer_epoch" { 32 } else { 64 }))
        };
        append["after"] = encoded(&bad);
        assert!(apply(&first, &append).is_err());
    }
    let mut bad = next.clone();
    bad["requests"][format!("{:032x}", 1)]["body"]["text"] = json!("rebound");
    append["after"] = encoded(&bad);
    assert!(apply(&first, &append).is_err());
    append["after"] = encoded(&projection(2));
    assert!(apply(&first, &append).is_err());
    append["after"] = c["after"].clone();
    assert!(apply(&first, &append).is_err());
    for field in ["actor", "target", "ticket", "audit_id", "path", "after"] {
        let mut bad = c.clone();
        bad[field] = json!("invalid");
        assert!(apply(&empty, &bad).is_err());
    }
    for path in [
        CLOCK_PATH,
        "/data/runtime",
        "/data/runtime/work-clock.json/child",
    ] {
        let mut bad = c.clone();
        bad["method"] = json!("manage.write");
        bad["actor"] = json!(format!("hub:{}", "a".repeat(64)));
        bad["path"] = json!(path);
        for after in [Value::Null, json!("00")] {
            bad["after"] = after;
            assert!(apply(&empty, &bad).is_err());
        }
    }
}
#[test]
fn request_clock_projection_closed_canonical_and_bounded() {
    use coglet_types::work_clock::{MAX_PROJECTION_BYTES, RequestClocks};
    let good = serde_json::to_vec(&projection(1)).unwrap();
    assert!(RequestClocks::decode(&good).is_some());
    let raw = String::from_utf8(good.clone()).unwrap();
    for bytes in [
        format!("{raw}\n").into_bytes(),
        raw.replacen("{", "{\"requests\":{},", 1).into_bytes(),
        b"null".to_vec(),
        b"[]".to_vec(),
        vec![b' '; MAX_PROJECTION_BYTES + 1],
    ] {
        assert!(RequestClocks::decode(&bytes).is_none());
    }
    for key in ["unknown", "owner", "text", "deadline", "request", "kind"] {
        let mut p = projection(1);
        p["requests"][format!("{:032x}", 1)]["body"][key] = json!(false);
        assert!(RequestClocks::decode(&serde_json::to_vec(&p).unwrap()).is_none());
    }
    let mut p = projection(1);
    p["unknown"] = json!(true);
    assert!(RequestClocks::decode(&serde_json::to_vec(&p).unwrap()).is_none());
    let mut p = projection(1);
    p["requests"][format!("{:032x}", 1)]["correlation"] = json!("A".repeat(32));
    assert!(RequestClocks::decode(&serde_json::to_vec(&p).unwrap()).is_none());
    let mut p = json!({"requests":{}});
    for id in 1..=129 {
        p["requests"]
            .as_object_mut()
            .unwrap()
            .extend(projection(id)["requests"].as_object().unwrap().clone());
    }
    assert!(RequestClocks::decode(&serde_json::to_vec(&p).unwrap()).is_none());
}

#[test]
fn request_clock_initial_and_zero_step_archives_validate_shape_bounds_and_owner() {
    use crate::Runtime;
    let mut setup = fixture();
    setup["manifest"]["id"] = mapping()["executor"].clone();
    setup["inputs"]["coglet"] = mapping()["executor"].clone();
    setup["initial_files"][CLOCK_PATH] = encoded(&projection(1));
    let runtime = Runtime::from_fixture(&setup).unwrap();
    let good = runtime.export_trace(&setup["inputs"]["trace_id"]).unwrap();
    assert!(good["records"].as_array().unwrap().is_empty());
    assert_eq!(
        Runtime::import_trace(&good)
            .unwrap()
            .export_trace(&good["trace_id"])
            .unwrap(),
        good
    );
    let mut foreign = projection(1);
    foreign["requests"][format!("{:032x}", 1)]["mapping"]["executor"] =
        json!(format!("coglet:{}", "4".repeat(64)));
    foreign["requests"][format!("{:032x}", 1)]["body"]["executor"] =
        json!(format!("coglet:{}", "4".repeat(64)));
    let mut full = json!({"requests":{}});
    for id in 1..=129 {
        full["requests"]
            .as_object_mut()
            .unwrap()
            .extend(projection(id)["requests"].as_object().unwrap().clone());
    }
    let raw = serde_json::to_vec(&projection(1)).unwrap();
    let mut noncanonical = raw;
    noncanonical.push(b'\n');
    for (bad, expected) in [
        (hex::encode(b"projection"), "initial Work"),
        (
            encoded(&foreign).as_str().unwrap().to_owned(),
            "executor mismatch",
        ),
        (encoded(&full).as_str().unwrap().to_owned(), "initial Work"),
        (hex::encode(noncanonical), "initial Work"),
        (
            hex::encode(vec![
                b' ';
                coglet_types::work_clock::MAX_PROJECTION_BYTES + 1
            ]),
            "initial Work",
        ),
    ] {
        let mut bad_setup = setup.clone();
        bad_setup["initial_files"][CLOCK_PATH] = json!(bad);
        assert!(
            Runtime::from_fixture(&bad_setup)
                .err()
                .unwrap()
                .contains(expected)
        );
        let mut trace = good.clone();
        trace["initial_files"][CLOCK_PATH] = json!(bad);
        // Demand the semantic refusal, never merely a stale tree-hash rejection.
        assert!(
            Runtime::import_trace(&trace)
                .err()
                .unwrap()
                .contains(expected)
        );
    }
}
