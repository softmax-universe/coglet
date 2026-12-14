//! Bounded precommit capacity of the durable logical `/logs` stream.
use super::*;

struct Appender(&'static [u8]);
impl Engine for Appender {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        host.guest_write("/logs/stdout", self.0)?;
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

#[test]
fn capacity_refusal_is_a_recorded_abort_before_commit_and_never_drops_history() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "log")
        .unwrap()["steps"][0]["send"]
        .clone();
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    let step = |service: &mut RuntimeService, seq: u64, bytes: &'static [u8]| {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(seq);
        event["logical_time"] = json!(10 + seq);
        service.enqueue(event).unwrap();
        let mut context = setup["inputs"].clone();
        context["logical_time"] = json!(10 + seq);
        service
            .run_next(&context, &mut Appender(bytes))
            .unwrap()
            .unwrap()
    };
    let first = step(&mut service, 0, b"kept");
    assert_eq!(first["journal"]["status"], "committed");
    let high = service.log_highwater();
    assert!(high > 0);
    // Room for exactly the current history: the next append is refused.
    service.store.set_log_capacity(high);
    let refused = step(&mut service, 1, b"kept+refused");
    assert_eq!(refused["journal"]["status"], "aborted");
    assert_eq!(refused["journal"]["failure"]["kind"], "host_bytes");
    assert_eq!(
        refused["journal"]["failure"]["error"]["code"],
        "resource_exhausted"
    );
    assert_eq!(
        refused["journal"]["input_hash"],
        refused["journal"]["output_hash"]
    );
    assert_eq!(service.log_highwater(), high, "no partial or dropped bytes");
    assert_eq!(service.read_log(0, 1 << 20).unwrap().len() as u64, high);
    // Capacity restored: later appends continue at the same offsets.
    service.store.set_log_capacity(1 << 20);
    let third = step(&mut service, 2, b"kept+later");
    assert_eq!(third["journal"]["status"], "committed");
    let all = service.read_log(0, 1 << 20).unwrap();
    let text = String::from_utf8(all).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[1].starts_with("{\"file_offset\":4,"), "{}", lines[1]);
}

#[test]
fn unexplained_logs_growth_is_refused_before_any_wal_write() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "log")
        .unwrap()["steps"][0]["send"]
        .clone();
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("w.wal"), &setup, 8).unwrap();
    let mut grown = serde_json::to_value(&service.state).unwrap();
    grown["runtime"]["files"]["/logs/sneaky"] = json!(hex::encode(b"x"));
    let before = std::fs::metadata(dir.path().join("w.wal")).unwrap().len();
    let error = service.store.commit(&grown, None).unwrap_err();
    assert!(error.contains("does not account"), "{error}");
    assert_eq!(
        std::fs::metadata(dir.path().join("w.wal")).unwrap().len(),
        before
    );
    assert!(service.store.is_healthy());
}
