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
    let mut s =
        SurfaceSession::new(crate::SurfaceBinding::new(surface, vec![owner.into()]).unwrap());
    for frame in handshake(owner, now, now + 1_000_000_000) {
        assert_eq!(s.send(&cbor(&frame).unwrap(), now), 0);
    }
    s
}
fn handshake(owner: &str, now: u64, expires: u64) -> [Value; 3] {
    let surface = format!("surface:{}", "b".repeat(64));
    [
        json!({"type":"hello","body":{"surface":surface,"offer":{"versions":["0.1"]},"clock":now,"correlation_id":"1".repeat(32)}}),
        json!({"type":"capabilities","body":{"revision":1,"clock":now,"entries":[
            {"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{}},
            {"name":"speech.work","events":[],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{"speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}
        ],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_result"],"resources":["audio.mic","audio.speaker"],"expires":expires}],"correlation_id":"3".repeat(32)}}),
    ]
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
fn retention_restart_preserves_staged_receipts_exactly_across_wal_reopen() {
    let (dir, setup, service, _) = fixture();
    let wal = dir.path().join("wal");
    let before = serde_json::to_value(&service.state).unwrap();
    let staged = before["staged_boundary"].clone();
    assert!(staged.is_object(), "fixture must exercise staged receipts");
    assert!(
        !staged["changes"].as_array().unwrap().is_empty(),
        "a vacant staged frame would not prove receipt preservation"
    );
    assert_eq!(before["runtime"]["unresolved_attempt"], Value::Null);
    let prefix = std::fs::read(&wal).unwrap();
    drop(service);

    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    sample(&mut service, "boot-a", EXPIRED);
    assert_eq!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap(),
        1
    );
    let after = serde_json::to_value(&service.state).unwrap();
    assert_eq!(after["staged_boundary"], staged);
    assert_eq!(after["runtime"], before["runtime"]);
    assert_eq!(after["router"], before["router"]);
    let id = format!("{:032x}", 10);
    assert_eq!(after["dispatches"][&id]["outcome"], Value::Null);
    let mut historical = after.clone();
    historical["dispatches"][&id]["stopped"] = json!(false);
    historical["dispatches"][&id]
        .as_object_mut()
        .unwrap()
        .remove("retention_retired_at");
    assert_eq!(historical, before, "no history except the fence may change");
    let appended = std::fs::read(&wal).unwrap();
    assert!(appended.starts_with(&prefix));
    assert!(appended.len() > prefix.len());
    drop(service);

    let service = RuntimeService::open(&wal, &setup, 128).unwrap();
    assert_eq!(serde_json::to_value(&service.state).unwrap(), after);
    assert_eq!(std::fs::read(&wal).unwrap(), appended);
}

#[test]
fn retention_restart_refuses_unresolved_attempt_without_changing_history() {
    let (dir, setup, mut service, _) = fixture();
    let wal = dir.path().join("wal");
    // Model an unresolved input fence without inventing an engine completion.
    let mut next = service.state.clone();
    next.runtime.unresolved_attempt = Some(setup["inputs"].clone());
    // Exercise the guard directly: constructing a reservation is not an
    // engine-attempt fixture and must not be persisted as a valid router prefix.
    service.state = next;
    let before = serde_json::to_value(&service.state).unwrap();
    assert!(before["staged_boundary"].is_object());
    assert!(before["runtime"]["unresolved_attempt"].is_object());
    let prefix = std::fs::read(&wal).unwrap();
    sample(&mut service, "boot-a", EXPIRED);
    assert!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap_err()
            .contains("attempt reconciliation")
    );
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    assert_eq!(std::fs::read(&wal).unwrap(), prefix);
}

#[test]
fn retention_restart_refuses_browser_origin_and_work_without_writes() {
    use crate::browser_work::{BrowserAdmission, BrowserBinding, BrowserOriginPin};
    use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN};

    // These are guard fixtures, not browser admission/authority qualification.
    for browser_work in [false, true] {
        let (dir, setup, mut service, s) = fixture();
        let wal = dir.path().join("wal");
        let owner = setup["manifest"]["id"].as_str().unwrap();
        let binding = BrowserBinding {
            role: "browser-work/v1".into(),
            browser_executor: owner.into(),
            wasm_sha256: "a".repeat(64),
            browser_adapter: s.surface().into(),
            intent_catalog_sha256: INTENT_PIN.into(),
            browser_catalog_sha256: BROWSER_PIN.into(),
            generation: 1,
        };
        let id = format!("{:032x}", 10);
        let mut next = service.state.clone();
        let dispatch = next.dispatches.get_mut(&id).unwrap();
        assert!(!dispatch.stopped && dispatch.terminal_at.is_none());
        if browser_work {
            dispatch.browser_work = Some(
                serde_json::from_value::<BrowserAdmission>(json!({
                    "registration": {
                        "binding": binding, "revision": "a".repeat(64),
                        "code_generation": 1, "delegation_generation": 1,
                        "history_digest": "b".repeat(64),
                        "router": s.surface(), "device": "device:test"
                    },
                    "config": {"binding": binding, "router_source": s.surface(),
                        "owner": owner, "origins": ["https://example.com"]},
                    "request": {}, "request_digest": "c".repeat(64),
                    "correlation": id, "router_epoch": 1, "browser_epoch": 1,
                    "admitted_at": PREPARED, "open": null, "keep": null, "fenced": false
                }))
                .unwrap(),
            );
        } else {
            dispatch.browser_origin = Some(BrowserOriginPin {
                binding,
                config_sha256: "c".repeat(64),
                speech_source: s.surface().into(),
                speech_epoch: 1,
                router_epoch: 1,
            });
        }
        // Reopen has its own browser fencing; isolate this operation's guard.
        service.state = next;
        assert!(!service.state.browser_custody.contained);
        let before = serde_json::to_value(&service.state).unwrap();
        let prefix = std::fs::read(&wal).unwrap();
        sample(&mut service, "boot-a", EXPIRED);
        assert!(
            service
                .retire_expired_dispatches_for_local_restart()
                .unwrap_err()
                .contains("cannot retire browser work")
        );
        assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
        assert_eq!(std::fs::read(&wal).unwrap(), prefix);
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

#[test]
fn reboot_expires_retained_authority_and_preserves_history() {
    let (dir, setup, service, _) = fixture();
    let wal = dir.path().join("wal");
    let prefix = std::fs::read(&wal).unwrap();
    let before = serde_json::to_value(&service.state).unwrap();
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    // Reproduction: a new boot whose uptime is shorter than the old one.
    sample(&mut service, "boot-b", 5);
    for error in [
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap_err(),
        service.supervised_now().unwrap_err(),
    ] {
        assert_eq!(error, "runtime clock continuity unavailable after reboot");
    }
    assert_eq!(std::fs::read(&wal).unwrap(), prefix);
    let (seq, old_clock) = service.state.surface_sequences.values().next().unwrap();
    assert_eq!((*seq, *old_clock), (9, PREPARED + 1));
    assert!(service.fence_changed_boot_for_local_restart().unwrap());
    // Killed between the two commits: the next launch still retires.
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    sample(&mut service, "boot-b", 5);
    assert!(!service.fence_changed_boot_for_local_restart().unwrap());
    assert_eq!(
        service
            .retire_expired_dispatches_for_local_restart()
            .unwrap(),
        1
    );
    let now = service.supervised_now().unwrap();
    assert!(now >= DEADLINE + 86_400_000_000);
    let owner = setup["manifest"]["id"].as_str().unwrap();
    let s = session(owner, now);
    assert!(
        service
            .next_dispatch(&s, &Default::default(), now)
            .unwrap()
            .is_none()
    );
    assert!(std::fs::read(&wal).unwrap().starts_with(&prefix));
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    sample(&mut service, "boot-b", 1_000_005);
    assert_eq!(service.supervised_now().unwrap(), now + 1_000_000);
    let mut after = serde_json::to_value(&service.state).unwrap();
    let id = format!("{:032x}", 10);
    after["dispatches"][&id]["stopped"] = json!(false);
    after["dispatches"][&id]
        .as_object_mut()
        .unwrap()
        .remove("retention_retired_at");
    after["clock_anchor"] = before["clock_anchor"].clone();
    assert_eq!(after["surface_sequences"][s.surface()], json!([9, 0]));
    after["surface_sequences"] = before["surface_sequences"].clone();
    assert_eq!(
        after, before,
        "only the anchor, adapter clocks and the retransmission fence change"
    );
    // A real late receipt is still accepted, never invented. The adapter's clock
    // restarted with the boot, but its sequence cannot be replayed.
    let now = now + 1_000_000;
    assert!(
        service
            .record_surface_outcome(&s, &outcome(&s, &id, 9, 5_000), now)
            .unwrap_err()
            .contains("rollback")
    );
    service
        .record_surface_outcome(&s, &outcome(&s, &id, 10, 5_000), now)
        .unwrap();
    assert!(
        service
            .record_surface_outcome(&s, &outcome(&s, &id, 11, 4_999), now)
            .is_err(),
        "the new boot's adapter clock is monotonic again"
    );
    sample(&mut service, "boot-c", 0);
    assert!(service.supervised_now().is_err());
    assert!(service.fence_changed_boot_for_local_restart().unwrap());
    assert!(service.supervised_now().unwrap() > now);
}

/// The complete wire path the app uses at its first launch after a reboot.
#[test]
fn reboot_accepts_app_frames_with_a_restarted_adapter_clock() {
    let (dir, setup, service, _) = fixture();
    drop(service);
    let mut service = RuntimeService::open(&dir.path().join("wal"), &setup, 128).unwrap();
    sample(&mut service, "boot-b", 5);
    assert!(service.fence_changed_boot_for_local_restart().unwrap());
    service
        .retire_expired_dispatches_for_local_restart()
        .unwrap();
    let now = service.supervised_now().unwrap();
    let owner = setup["manifest"]["id"].as_str().unwrap();
    let id = format!("{:032x}", 10);
    let service = Arc::new(std::sync::Mutex::new(service));
    let epoch = service
        .lock()
        .unwrap()
        .state
        .surface_epochs
        .values()
        .next()
        .map_or(1, |e| e + 1);
    let mut s = SurfaceSession::with_service(
        crate::SurfaceBinding::new(format!("surface:{}", "b".repeat(64)), vec![owner.into()])
            .unwrap(),
        service.clone(),
    )
    .unwrap();
    let uptime = 5_000;
    assert!(uptime < PREPARED);
    let event = outcome(&s, &id, 10, uptime);
    for mut frame in handshake(owner, uptime, now + 1_000_000_000) {
        if frame["type"] == "grants" {
            frame["body"]["epoch"] = json!(epoch);
        }
        assert_eq!(s.send(&cbor(&frame).unwrap(), now), 0, "{frame}");
    }
    let frame = json!({"type":"event","body":event});
    assert_eq!(s.send(&cbor(&frame).unwrap(), now), 0);
    assert!(!s.is_closed());
    assert!(
        service.lock().unwrap().state.dispatches[&id]
            .outcome
            .is_some()
    );
}

#[test]
fn reboot_horizon_covers_timers_and_refuses_unsafe_state_without_writes() {
    let (dir, _, mut service, _) = fixture();
    let wal = dir.path().join("wal");
    let floor = service.retained_horizon().unwrap();
    assert!(floor >= DEADLINE + 86_400_000_000);
    let late = floor + 7;
    service
        .state
        .runtime
        .pending_timers
        .insert("7".repeat(32), json!({"id":"7".repeat(32),"at":late}));
    assert_eq!(service.retained_horizon().unwrap(), late);

    let bytes = std::fs::read(&wal).unwrap();
    // Same boot: no recovery, no write.
    sample(&mut service, "boot-a", 10);
    assert!(!service.fence_changed_boot_for_local_restart().unwrap());
    sample(&mut service, "boot-b", 10);
    // A guest may set a timer for the end of time. It stays pending; it must
    // neither block recovery nor drag the clock.
    service
        .state
        .runtime
        .pending_timers
        .get_mut(&"7".repeat(32))
        .unwrap()["at"] = json!(u64::MAX);
    assert_eq!(service.retained_horizon().unwrap(), floor);
    service.state.runtime.pending_timers.clear();
    // An action deadline is authority: refuse, never wrap or clamp.
    let action = json!({"deadline":u64::MAX});
    service
        .state
        .runtime
        .pending_actions
        .insert("8".repeat(32), action);
    assert!(
        service
            .fence_changed_boot_for_local_restart()
            .unwrap_err()
            .contains("overflow")
    );
    service
        .state
        .runtime
        .pending_actions
        .remove(&"8".repeat(32));
    // Work staged for the next boundary counts as well.
    let staged = &mut service.state.staged_boundary.as_mut().unwrap().runtime;
    let action = json!({"deadline":late + 1});
    staged.pending_actions.insert("8".repeat(32), action);
    assert_eq!(service.retained_horizon().unwrap(), late + 1);
    let staged = &mut service.state.staged_boundary.as_mut().unwrap().runtime;
    staged.pending_actions.remove(&"8".repeat(32));
    service.state.runtime.unresolved_attempt = Some(json!({}));
    assert!(
        service
            .fence_changed_boot_for_local_restart()
            .unwrap_err()
            .contains("attempt reconciliation")
    );
    service.state.runtime.unresolved_attempt = None;
    service.state.browser_custody.contained = true;
    assert!(
        service
            .fence_changed_boot_for_local_restart()
            .unwrap_err()
            .contains("unmanaged")
    );
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        bytes,
        "refusals write nothing"
    );
}
