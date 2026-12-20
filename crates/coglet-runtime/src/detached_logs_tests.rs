//! The original detached worker's own ordered `/logs` appends reach the WAL with
//! its step, through explicit custody (not an ambient staging slot).
use super::*;

struct Logs;
impl Engine for Logs {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        // Interleaved across two files; order must survive exactly.
        host.guest_write("/logs/stdout", b"OUT")?;
        host.guest_write("/logs/other", b"A")?;
        host.guest_write("/logs/stdout", b"OUTX")?;
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

fn lines(service: &RuntimeService) -> Vec<String> {
    String::from_utf8(service.read_log(0, 1 << 20).unwrap())
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn detached_worker_logs_publish_in_original_order_with_the_step_and_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    recovery::prepared(&mut original, &setup);
    original.manage_executing = true;
    let run = original
        .prepare_detached(&setup["inputs"])
        .unwrap()
        .unwrap();
    let shared = std::sync::Arc::new(std::sync::Mutex::new(original));
    RuntimeService::execute_detached(&shared, run, &mut Logs, &|f| f(), &|_, _| Ok(())).unwrap();
    let expected = vec![
        "{\"file_offset\":0,\"hex\":\"4f5554\",\"path\":\"/logs/stdout\"}".to_owned(),
        "{\"file_offset\":0,\"hex\":\"41\",\"path\":\"/logs/other\"}".to_owned(),
        "{\"file_offset\":3,\"hex\":\"58\",\"path\":\"/logs/stdout\"}".to_owned(),
    ];
    let locked = shared.lock().unwrap();
    assert_eq!(locked.records().len(), 1);
    assert_eq!(locked.records()[0]["status"], "committed");
    assert_eq!(lines(&locked), expected);
    drop(locked);
    drop(shared);
    let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(lines(&reopened), expected);
}
