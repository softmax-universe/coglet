use super::*;
use std::sync::Arc;

const PREPARED: u64 = 16_093_547;
const DEADLINE: u64 = 45_378_235;
const EXPIRED: u64 = 348_275_709_007;
fn sample(service: &mut RuntimeService, boot: &str, now: u64) {
    let boot = boot.to_owned();
    service.test_clock_sample = Some(Arc::new(move || Ok((boot.clone(), now + 100))));
}
fn session(owner: &str, now: u64) -> SurfaceSession {
    let surface = format!("surface:{}", "b".repeat(64));
    let mut s = SurfaceSession::new(
        crate::SurfaceBinding::new(surface.clone(), vec![owner.into()]).unwrap(),
    );
    for frame in [
        json!({"type":"hello","body":{"surface":surface,"offer":{"versions":["0.1"]},"clock":now,"correlation_id":"1".repeat(32)}}),
        json!({"type":"capabilities","body":{"revision":1,"clock":now,"entries":[
            {"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{}},
            {"name":"speech.work","events":[],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{"speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}
        ],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_result"],"resources":["audio.mic","audio.speaker"],"expires":now+1_000_000_000}],"correlation_id":"3".repeat(32)}}),
    ] {
        assert_eq!(s.send(&cbor(&frame).unwrap(), now), 0);
    }
    s
}
fn fixture() -> (tempfile::TempDir, Value, RuntimeService, SurfaceSession) {
    let dir = tempfile::tempdir().unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let owner = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let actions: Vec<_> = (1..=10).map(|i| {
        let id = format!("{i:032x}");
        json!({"coglet":owner,"id":id,"capability":"speech.work_result","args":{"turn":"6".repeat(32),"call":id,"epoch":1,"status":"succeeded","value":{}},"deadline":DEADLINE,"correlation_id":id})
    }).collect();
    setup["initial_actions"] = json!(actions);
    setup["initial_effect_ids"]["actions"] =
        json!(actions.iter().map(|a| a["id"].clone()).collect::<Vec<_>>());
    let mut service = RuntimeService::open(&dir.path().join("wal"), &setup, 128).unwrap();
    sample(&mut service, "boot-a", 0);
    service.supervised_now().unwrap();
    let s = session(&owner, PREPARED);
    for (i, action) in actions.iter().enumerate() {
        let id = action["id"].as_str().unwrap();
        service.prepare_dispatch(&s, id, PREPARED).unwrap();
        service
            .record_surface_accept(
                &s,
                &json!({"id":id,"correlation_id":id,"accepted":true}),
                PREPARED,
            )
            .unwrap();
        if i < 9 {
            service
                .record_surface_outcome(
                    &s,
                    &outcome(&s, id, i as u64 + 1, PREPARED + 1),
                    PREPARED + 1,
                )
                .unwrap();
        }
    }
    (dir, setup, service, s)
}
fn outcome(s: &SurfaceSession, id: &str, seq: u64, now: u64) -> Value {
    json!({"source":s.surface(),"kind":"action.outcome","seq":seq,"logical_time":now,"correlation_id":id,
        "payload":{"id":id,"correlation_id":id,"status":"failed","error":{"code":"unavailable","message":"adapter unavailable","retryable":false}}})
}

#[test]
fn explicit_retention_restart_preserves_old_history_and_accepts_real_late_receipt() {
    // Sanitized production shape: ten retained IDs, nine terminal, one accepted
    // speech.work_result with no terminal; exact observed open-action times.
    let (dir, setup, service, _) = fixture();
    let wal = dir.path().join("wal");
    let prefix = std::fs::read(&wal).unwrap();
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&wal).unwrap().ino()
    };
    let before = serde_json::to_value(&service.state).unwrap();
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    sample(&mut service, "boot-a", EXPIRED);
    let owner = setup["manifest"]["id"].as_str().unwrap();
    let s = session(owner, EXPIRED);
    let id = format!("{:032x}", 10);
    assert!(
        service
            .prepare_dispatch(&s, &id, EXPIRED)
            .unwrap_err()
            .contains("retention reconciliation")
    );
    assert!(
        service
            .next_dispatch(&s, &Default::default(), EXPIRED)
            .is_err()
    );
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        prefix,
        "ordinary reconnect writes no retirement"
    );
    assert_eq!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap(),
        1
    );
    assert!(
        service
            .next_dispatch(&s, &Default::default(), EXPIRED)
            .unwrap()
            .is_none()
    );
    assert!(
        service
            .prepare_dispatch(&s, &id, EXPIRED)
            .unwrap_err()
            .contains("historical receipts only")
    );
    let mut after = serde_json::to_value(&service.state).unwrap();
    assert_eq!(after["dispatches"][&id]["retention_retired_at"], EXPIRED);
    assert_eq!(after["dispatches"][&id]["outcome"], Value::Null);
    after["dispatches"][&id]["stopped"] = json!(false);
    after["dispatches"][&id]
        .as_object_mut()
        .unwrap()
        .remove("retention_retired_at");
    assert_eq!(
        after, before,
        "only audited retransmission fence may change"
    );
    let once = std::fs::read(&wal).unwrap();
    assert!(once.starts_with(&prefix));
    assert_eq!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap(),
        0
    );
    assert_eq!(std::fs::read(&wal).unwrap(), once);
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    assert_eq!(
        service.state.dispatches[&id].retention_retired_at,
        Some(EXPIRED)
    );
    assert!(
        service
            .next_dispatch(&s, &Default::default(), EXPIRED)
            .unwrap()
            .is_none()
    );
    assert!(
        service
            .record_surface_outcome(&s, &outcome(&s, &id, 10, EXPIRED + 1), EXPIRED + 1)
            .unwrap()
    );
    drop(service);
    let service = RuntimeService::open(&wal, &setup, 128).unwrap();
    assert!(service.state.dispatches[&id].outcome.is_some());
    assert!(std::fs::read(&wal).unwrap().starts_with(&prefix));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&wal).unwrap().ino(), inode);
    }
}

#[test]
fn retention_restart_does_not_waive_bounds_or_guess_clock() {
    let (dir, _, mut service, _) = fixture();
    let wal = dir.path().join("wal");
    let prefix = std::fs::read(&wal).unwrap();
    for (boot, now) in [("boot-a", PREPARED - 1), ("boot-b", EXPIRED)] {
        sample(&mut service, boot, now);
        assert!(
            service
                .retire_expired_dispatches_for_local_restart()
                .is_err()
        );
        assert_eq!(std::fs::read(&wal).unwrap(), prefix);
    }
    sample(&mut service, "boot-a", DEADLINE + 86_400_000_000 - 1);
    assert_eq!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap(),
        0
    );
    assert_eq!(std::fs::read(&wal).unwrap(), prefix);
    sample(&mut service, "boot-a", DEADLINE + 86_400_000_000);
    assert_eq!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap(),
        1
    );
}

#[test]
fn retention_restart_requires_existing_epoch_and_preserves_browser_boundary() {
    let (dir, _, mut service, _) = fixture();
    let wal = dir.path().join("wal");
    let prefix = std::fs::read(&wal).unwrap();
    sample(&mut service, "boot-a", EXPIRED);
    service.state.browser_custody.contained = true;
    assert!(
        service
            .retire_expired_dispatches_for_local_restart()
            .is_err()
    );
    service.state.browser_custody.contained = false;
    service.state.clock_anchor = None;
    assert!(
        service
            .retire_expired_dispatches_for_local_restart()
            .is_err()
    );
    assert_eq!(std::fs::read(&wal).unwrap(), prefix);
}
