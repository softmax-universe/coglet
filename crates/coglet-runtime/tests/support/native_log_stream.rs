//! Native guest `/logs` stream ordering through the real WASI/host seams.
use super::native_engine_cases::with_wasm;
use super::*;
use coglet_runtime::{NativeEngine, RuntimeService};

/// stdout, stderr, a guest-opened /logs file and host structured output are
/// recorded in true invocation order, atomically with the committed step.
#[test]
fn native_log_stream_orders_stdio_files_and_host_output_by_invocation() {
    let _guard = FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let entry = coglet_runtime::cbor(&json!({"level":"info","message":"m","fields":{}})).unwrap();
    let escaped: String = entry.iter().map(|b| format!("\\{b:02x}")).collect();
    let write = |fd: &str, ptr: u32, len: u32| {
        format!(
            "i32.const 64 i32.const {ptr} i32.store i32.const 68 i32.const {len} i32.store \
             {fd} i32.const 64 i32.const 1 i32.const 88 call $fd_write drop "
        )
    };
    let body = format!(
        "{} {} i32.const 100 i32.const {} call $log drop \
         i32.const 5 i32.const 0 i32.const 0 i32.const 7 i32.const 1 i64.const 64 i64.const 0 \
         i32.const 1 i32.const 80 call $path_open drop {} {} i32.const 0",
        write("i32.const 1", 16, 4),
        write("i32.const 2", 24, 4),
        entry.len(),
        write("i32.const 80 i32.load", 32, 4),
        write("i32.const 1", 40, 4),
    );
    let code = wat::parse_str(format!(
        r#"(module
(import "wasi_snapshot_preview1" "path_open" (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
(import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
(memory (export "memory") 1 2)
(data (i32.const 0) "app.log") (data (i32.const 16) "OUT1") (data (i32.const 24) "ERR1")
(data (i32.const 32) "FILE") (data (i32.const 40) "OUT2") (data (i32.const 100) "{escaped}")
(func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
(func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body}))"#
    ))
    .unwrap();
    let setup = with_wasm(setup(), &code);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(1);
    service.enqueue(event).unwrap();
    let mut context = setup["inputs"].clone();
    context["budgets"] = setup["manifest"]["budgets"].clone();
    context["grants"] = json!(["expression.set_expression"]);
    context["logical_time"] = json!(1);
    let mut native = NativeEngine::new(code, &context["budgets"], 8_388_608, 65_536).unwrap();
    let result = service.run_next(&context, &mut native).unwrap().unwrap();
    assert_eq!(result["journal"]["status"], "committed", "{result}");
    let parse = |service: &RuntimeService| -> Vec<(String, u64, Vec<u8>)> {
        let raw = service.read_log(0, 1 << 30).unwrap();
        raw.split_inclusive(|b| *b == b'\n')
            .map(|line| {
                let v: Value = serde_json::from_slice(&line[..line.len() - 1]).unwrap();
                (
                    v["path"].as_str().unwrap().to_owned(),
                    v["file_offset"].as_u64().unwrap(),
                    hex::decode(v["hex"].as_str().unwrap()).unwrap(),
                )
            })
            .collect()
    };
    let expected: Vec<(String, u64, Vec<u8>)> = vec![
        ("/logs/stdout".into(), 0, b"OUT1".to_vec()),
        ("/logs/stderr".into(), 0, b"ERR1".to_vec()),
        (
            "/logs/events.jsonl".into(),
            0,
            b"{\"fields\":{},\"level\":\"info\",\"message\":\"m\"}\n".to_vec(),
        ),
        ("/logs/app.log".into(), 0, b"FILE".to_vec()),
        ("/logs/stdout".into(), 4, b"OUT2".to_vec()),
    ];
    assert_eq!(parse(&service), expected);
    // The stream agrees with the committed file bytes of every log file.
    let files = &result["journal"]["output_files"];
    let file = |path: &str| hex::decode(files[path].as_str().unwrap()).unwrap();
    assert_eq!(file("/logs/stdout"), b"OUT1OUT2");
    assert_eq!(file("/logs/app.log"), b"FILE");
    drop(service);
    let service = RuntimeService::open(&wal, &setup, 128).unwrap();
    assert_eq!(parse(&service), expected);
}
