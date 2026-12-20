//! Native origin custody. Remote Work assignment/provider integration is separate.
#[cfg(feature = "device")]
#[path = "work_origin_peer_tests.rs"]
mod peer_tests;
use super::*;
use crate::RuntimeClockSource;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

struct Fixture {
    dir: tempfile::TempDir,
    setup: Value,
    catalog: TrustedExtensionCatalog,
    service: Arc<Mutex<RuntimeService>>,
    clock: Arc<AtomicU64>,
    action: Value,
}
impl Fixture {
    fn new(origin: u64, lifetime: u64) -> Self {
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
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
        setup["inputs"]["logical_time"] = json!(origin);
        setup["inputs"]["events"][0]["logical_time"] = json!(origin);
        let action = json!({"coglet":setup["manifest"]["id"],"id":"1".repeat(32),
            "capability":"intent.request","args":{"request":"2".repeat(32),"owner":setup["manifest"]["id"],
            "executor":format!("coglet:{}","b".repeat(64)),"turn":"3".repeat(32),"call":"4".repeat(32),
            "epoch":16,"deadline":origin+lifetime,"kind":"remember","text":"synthetic cobalt key"},
            "deadline":origin+lifetime,"correlation_id":"5".repeat(32)});
        setup["guest_script"]["calls"] = json!([{"op":"emit","argument":action,"result":0}]);
        let catalog = TrustedExtensionCatalog::from_pinned_bytes(
            include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
            "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut service = RuntimeService::open_with_catalog(
            &dir.path().join("wal"),
            &setup,
            128,
            catalog.clone(),
        )
        .unwrap();
        let clock = Arc::new(AtomicU64::new(100));
        let read = clock.clone();
        service.test_clock_sample = Some(Arc::new(move || {
            Ok(("original-work-boot".into(), read.load(Ordering::SeqCst)))
        }));
        // Retain the genuine native anchor through the normal native clock API.
        // Only its initial logical epoch is set by this isolated fixture.
        service.state.runtime.time = origin;
        service.supervised_now().unwrap();
        Self {
            dir,
            setup,
            catalog,
            service: Arc::new(Mutex::new(service)),
            clock,
            action,
        }
    }
    fn emit(&self) -> Value {
        let mut service = self.service.lock().unwrap();
        service
            .enqueue(self.setup["inputs"]["events"][0].clone())
            .unwrap();
        service
            .run_next(
                &self.setup["inputs"],
                &mut MockEngine::new(self.setup["guest_script"].clone()),
            )
            .unwrap()
            .unwrap()
    }
}

#[test]
fn work_origin_exact_committed_action_and_expiry_without_mutating_history() {
    for origin in [378_159_776_647, 105_118_250_710] {
        let f = Fixture::new(origin, 1_000_000);
        let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
        assert!(source.observe_work_request(&f.action).is_err());
        let result = f.emit();
        assert_eq!(result["journal"]["status"], "committed");
        assert_eq!(result["journal"]["actions"], json!([f.action]));
        let before = std::fs::read(f.dir.path().join("wal")).unwrap();
        let proof = source.observe_work_request(&f.action).unwrap();
        let pin = digest(&cbor(&f.action).unwrap());
        assert_eq!(
            source
                .observe_work_request_pin(&"1".repeat(32), &pin)
                .unwrap()
                .action(),
            &f.action
        );
        assert!(
            source
                .observe_work_request_pin(&"1".repeat(32), &"f".repeat(64))
                .is_err()
        );
        assert!(
            source
                .observe_work_request_pin(&"1".repeat(31), &pin)
                .is_err()
        );
        assert_eq!(proof.action(), &f.action);
        assert_eq!(proof.sample().logical_us(), origin);
        for field in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline", "text",
        ] {
            let mut wrong = f.action.clone();
            wrong["args"][field] = match field {
                "epoch" => json!(17),
                "deadline" => json!(origin + 900_000),
                "owner" | "executor" => json!(format!("coglet:{}", "6".repeat(64))),
                "text" => json!("changed synthetic text"),
                _ => json!("6".repeat(32)),
            };
            assert!(source.observe_work_request(&wrong).is_err(), "{field}");
        }
        for field in ["id", "coglet", "capability", "correlation_id", "deadline"] {
            let mut wrong = f.action.clone();
            wrong[field] = match field {
                "deadline" => json!(origin + 900_000),
                "coglet" => json!(format!("coglet:{}", "6".repeat(64))),
                "capability" => json!("intent.cancel"),
                _ => json!("6".repeat(32)),
            };
            assert!(source.observe_work_request(&wrong).is_err(), "{field}");
        }
        // Bad queries do not retire a valid emitter or mutate its WAL.
        assert!(proof.observe_current().is_ok());
        f.clock.store(1_000_099, Ordering::SeqCst);
        assert_eq!(proof.observe_current().unwrap().action(), &f.action);
        f.clock.store(1_000_100, Ordering::SeqCst);
        assert!(proof.observe_current().is_err());
        assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), before);
        let service = f.service.lock().unwrap();
        assert!(service.state.work_attempt_origin.is_none());
        assert_eq!(service.state.work_origins.len(), 1);
    }
}

#[test]
fn work_origin_reopen_preserves_record_but_never_rebinds_original_instance() {
    let f = Fixture::new(378_159_776_647, 1_000_000);
    f.emit();
    let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
    let original = source.observe_work_request(&f.action).unwrap();
    let anchor = original.sample().anchor().to_owned();
    let instance = original.sample().instance().to_owned();
    // Retire every live source before reopening the SAME original WAL.
    drop(original);
    drop(source);
    drop(f.service);
    let before = std::fs::read(f.dir.path().join("wal")).unwrap();
    let mut reopened =
        RuntimeService::open_with_catalog(&f.dir.path().join("wal"), &f.setup, 128, f.catalog)
            .unwrap();
    reopened.test_clock_sample = Some(Arc::new(|| Ok(("original-work-boot".into(), 200))));
    let reopened = Arc::new(Mutex::new(reopened));
    let source = RuntimeClockSource::bind(reopened.clone()).unwrap();
    let current = source.observe().unwrap();
    assert_eq!(current.anchor(), anchor);
    assert_ne!(current.instance(), instance);
    assert!(source.observe_work_request(&f.action).is_err());
    assert_eq!(
        reopened.lock().unwrap().store.records()[0]["actions"],
        json!([f.action])
    );
    assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), before);
}

#[test]
fn work_origin_surface_binding_resolves_original_outer_deadline_and_refuses_changed_tuple() {
    for origin in [378_159_776_647, 105_118_250_710] {
        let f = Fixture::new(origin, 1_000_000);
        let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
        let mut delivered = f.action.clone();
        delivered["deadline"] = json!(91_000_000);
        let pin = RuntimeService::work_request_binding_pin(&delivered).unwrap();
        let request = f.action["args"]["request"].as_str().unwrap();
        assert!(source.observe_work_request_binding(request, &pin).is_err());
        f.emit();
        let original = std::fs::read(f.dir.path().join("wal")).unwrap();
        let evidence = source.observe_work_request_binding(request, &pin).unwrap();
        assert_eq!(evidence.action(), &f.action);
        assert_ne!(evidence.action()["deadline"], delivered["deadline"]);
        assert_eq!(
            f.service
                .lock()
                .unwrap()
                .supervised_work_request_binding(request, &pin)
                .unwrap(),
            *evidence.sample()
        );
        for field in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline", "kind", "text",
        ] {
            let mut changed = delivered.clone();
            changed["args"][field] = match field {
                "epoch" => json!(17),
                "deadline" => json!(origin + 900_000),
                _ => json!("changed"),
            };
            let wrong = RuntimeService::work_request_binding_pin(&changed).unwrap();
            assert!(
                source
                    .observe_work_request_binding(request, &wrong)
                    .is_err(),
                "{field}"
            );
        }
        for field in ["coglet", "correlation_id"] {
            let mut changed = delivered.clone();
            changed[field] = json!("changed");
            let wrong = RuntimeService::work_request_binding_pin(&changed).unwrap();
            assert!(
                source
                    .observe_work_request_binding(request, &wrong)
                    .is_err(),
                "{field}"
            );
        }
        for (id, pin) in [
            ("2".repeat(31), pin.clone()),
            (request.into(), "A".repeat(64)),
            (request.into(), "f".repeat(64)),
        ] {
            assert!(source.observe_work_request_binding(&id, &pin).is_err());
        }
        f.clock.store(1_000_100, Ordering::SeqCst);
        assert!(source.observe_work_request_binding(request, &pin).is_err());
        assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), original);
    }
}

#[test]
fn work_origin_binding_refresh_refuses_later_duplicate_request() {
    let mut f = Fixture::new(378_159_776_647, 1_000_000);
    f.emit();
    let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
    let pin = RuntimeService::work_request_binding_pin(&f.action).unwrap();
    let request = f.action["args"]["request"].as_str().unwrap();
    let proof = source.observe_work_request_binding(request, &pin).unwrap();
    let action_proof = source.observe_work_request(&f.action).unwrap();
    let mut duplicate = f.action.clone();
    duplicate["id"] = json!("6".repeat(32));
    assert_eq!(
        RuntimeService::work_request_binding_pin(&duplicate).unwrap(),
        pin
    );
    f.setup["guest_script"]["calls"] = json!([{"op":"emit","argument":duplicate,"result":0}]);
    f.setup["inputs"]["events"][0]["seq"] = json!(1);
    let result = f.emit();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(result["journal"]["actions"], json!([duplicate]));
    let before = std::fs::read(f.dir.path().join("wal")).unwrap();
    assert!(source.observe_work_request_binding(request, &pin).is_err());
    assert!(proof.observe_current().is_err());
    assert!(action_proof.observe_current().is_err());
    assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), before);
}

#[test]
fn work_origin_missing_legacy_unbounded_and_rollback_refuse() {
    for case in ["legacy", "unbounded", "rollback", "initial"] {
        let f = Fixture::new(
            105_118_250_710,
            if case == "unbounded" {
                30_000_001
            } else {
                1_000_000
            },
        );
        if case == "initial" {
            // Input fixtures may seed actions, but these are NOT native emissions.
            f.service
                .lock()
                .unwrap()
                .state
                .runtime
                .pending_actions
                .insert("1".repeat(32), f.action.clone());
        } else {
            f.emit();
        }
        if case == "legacy" {
            f.service.lock().unwrap().state.work_origins.clear();
        }
        let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
        if case == "rollback" {
            assert!(source.observe_work_request(&f.action).is_ok());
            f.clock.store(200, Ordering::SeqCst);
            source.observe().unwrap();
            f.clock.store(150, Ordering::SeqCst);
            assert!(source.observe_work_request(&f.action).is_err());
            f.clock.store(400, Ordering::SeqCst);
        }
        if case == "unbounded" {
            f.clock.store(101, Ordering::SeqCst); // Remaining now <=30s cannot adopt it.
        }
        assert!(source.observe_work_request(&f.action).is_err(), "{case}");
        // No source query appends a frame or replays the original request.
        let before = std::fs::read(f.dir.path().join("wal")).unwrap();
        assert!(source.observe_work_request(&f.action).is_err());
        assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), before);
    }
}

#[cfg(feature = "native-engine")]
#[test]
fn work_origin_real_wamr_emission_and_detached_reconciliation() {
    for (detached, aborted) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut f = Fixture::new(378_159_776_647, 1_000_000);
        let raw = cbor(&f.action).unwrap();
        let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
        let tail = if aborted { "drop unreachable" } else { "" };
        let code = wat::parse_str(format!(
            r#"(module
            (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
            (memory (export "memory") 1 2) (data (i32.const 0) "{escaped}")
            (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
            (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
                i32.const 0 i32.const {} call $emit {tail}))"#,
            raw.len()
        ))
        .unwrap();
        f.setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
        let raw = hex::decode(
            f.setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
        provenance["rewritten_sha256"] = json!(digest(&code));
        f.setup["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(cbor(&provenance).unwrap()));
        let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000,
            "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
        f.setup["manifest"]["budgets"] = budgets.clone();
        f.setup["inputs"]["budgets"] = budgets.clone();
        // Recreate the fixture BEFORE any entry, not the original production WAL.
        drop(f.service);
        let path = f.dir.path().join("native-wal");
        let mut service =
            RuntimeService::open_with_catalog(&path, &f.setup, 128, f.catalog.clone()).unwrap();
        let read = f.clock.clone();
        service.test_clock_sample = Some(Arc::new(move || {
            Ok(("original-work-boot".into(), read.load(Ordering::SeqCst)))
        }));
        service.state.runtime.time = 378_159_776_647;
        service.supervised_now().unwrap();
        service
            .enqueue(f.setup["inputs"]["events"][0].clone())
            .unwrap();
        f.service = Arc::new(Mutex::new(service));
        let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
        let mut engine =
            crate::NativeEngine::new(code, &budgets, 16 * 1024 * 1024, 256 * 1024).unwrap();
        if detached {
            let run = f
                .service
                .lock()
                .unwrap()
                .prepare_detached(&f.setup["inputs"])
                .unwrap()
                .unwrap();
            RuntimeService::execute_detached(
                &f.service,
                run,
                &mut engine,
                &|f| f(),
                &|_, _| Ok(()),
            )
            .unwrap();
        } else {
            f.service
                .lock()
                .unwrap()
                .run_next(&f.setup["inputs"], &mut engine)
                .unwrap()
                .unwrap();
        }
        let service = f.service.lock().unwrap();
        let record = &service.store.records()[0];
        assert_eq!(
            record["status"],
            if aborted { "aborted" } else { "committed" }
        );
        assert_eq!(
            record["actions"],
            if aborted {
                json!([])
            } else {
                json!([f.action])
            }
        );
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(service.state.work_origins.len(), usize::from(!aborted));
        assert!(service.state.work_attempt_origin.is_none());
        drop(service);
        if aborted {
            assert!(source.observe_work_request(&f.action).is_err());
            continue;
        }
        assert_eq!(
            source.observe_work_request(&f.action).unwrap().action(),
            &f.action
        );
    }
}

#[test]
fn work_origin_unknown_attempt_reconciliation_keeps_original_emitter_not_recovery_instance() {
    let f = Fixture::new(378_159_776_647, 1_000_000);
    let (record, original_instance) = {
        let mut service = f.service.lock().unwrap();
        service
            .enqueue(f.setup["inputs"]["events"][0].clone())
            .unwrap();
        let (inputs, _, mut next) = service.begin_attempt(&f.setup["inputs"]).unwrap().unwrap();
        let instance = next.work_attempt_origin.as_ref().unwrap().instance.clone();
        let mut engine = MockEngine::new(f.setup["guest_script"].clone());
        let service = &mut *service;
        let mut attempt = DurableAttempt {
            engine: &mut engine,
            store: &mut service.store,
            before: &service.state,
            work_origin: next.work_attempt_origin.clone(),
            entered: None,
            authorized: None,
        };
        // Genuine durable begin and original output; deliberately omit result
        // commit. Reconciliation must not run the original guest a second time.
        let result = next.runtime.step(&inputs, &mut attempt).unwrap();
        assert!(attempt.entered.is_some());
        assert_eq!(result["journal"]["actions"], json!([f.action]));
        (result["journal"].clone(), instance)
    };
    drop(f.service);
    let mut service =
        RuntimeService::open_with_catalog(&f.dir.path().join("wal"), &f.setup, 128, f.catalog)
            .unwrap();
    service.test_clock_sample = Some(Arc::new(|| Ok(("original-work-boot".into(), 200))));
    assert!(service.state.runtime.unresolved_attempt.is_some());
    assert!(service.state.work_origins.is_empty());
    assert_eq!(
        service.state.work_attempt_origin.as_ref().unwrap().instance,
        original_instance
    );
    service.recover_attempt(&record).unwrap();
    assert!(service.state.runtime.unresolved_attempt.is_none());
    assert!(service.state.work_attempt_origin.is_none());
    assert_eq!(
        service.state.work_origins["11111111111111111111111111111111"].instance,
        original_instance
    );
    let bytes = std::fs::read(f.dir.path().join("wal")).unwrap();
    let source = RuntimeClockSource::bind(Arc::new(Mutex::new(service))).unwrap();
    assert!(source.observe_work_request(&f.action).is_err());
    assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), bytes);
}

#[test]
fn work_origin_fresh_binding_cannot_resurrect_observed_expiry() {
    let f = Fixture::new(105_118_250_710, 1_000_000);
    f.emit();
    let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
    let proof = source.observe_work_request(&f.action).unwrap();
    f.clock.store(1_000_100, Ordering::SeqCst);
    assert!(proof.observe_current().is_err());
    f.clock.store(200, Ordering::SeqCst);
    assert!(RuntimeClockSource::bind(f.service.clone()).is_err());
    assert!(proof.observe_current().is_err());
    f.clock.store(1_000_200, Ordering::SeqCst);
    assert!(RuntimeClockSource::bind(f.service.clone()).is_err());
}

#[test]
fn work_origin_expired_ledger_capacity_is_reclaimed_without_backfill() {
    let f = Fixture::new(105_118_250_710, 1_000_000);
    {
        let mut service = f.service.lock().unwrap();
        let mut origin = service.work_origin().unwrap().unwrap();
        // Synthetic capacity pressure, not 4096 independently executed steps.
        origin.logical_us -= coglet_types::work_clock::MAX_LIFETIME_US;
        service.state.work_origins = (2..4098)
            .map(|i| (format!("{i:032x}"), origin.clone()))
            .collect();
    }
    let result = f.emit();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(f.service.lock().unwrap().state.work_origins.len(), 1);
    let pin = digest(&cbor(&f.action).unwrap());
    assert!(
        f.service
            .lock()
            .unwrap()
            .supervised_work_request_pin(&"1".repeat(32), &pin)
            .is_ok()
    );
    drop(f.service);
    let mut reopened =
        RuntimeService::open_with_catalog(&f.dir.path().join("wal"), &f.setup, 128, f.catalog)
            .unwrap();
    reopened.test_clock_sample = Some(Arc::new(|| Ok(("original-work-boot".into(), 200))));
    assert!(
        reopened
            .supervised_work_request_pin(&"1".repeat(32), &pin)
            .is_err()
    );
}

#[test]
fn work_origin_full_ledger_does_not_strand_an_entered_authentic_outcome() {
    let f = Fixture::new(105_118_250_710, 1_000_000);
    {
        let mut service = f.service.lock().unwrap();
        let origin = service.work_origin().unwrap().unwrap();
        service.state.work_origins = (2..4098)
            .map(|i| (format!("{i:032x}"), origin.clone()))
            .collect();
    }
    let result = f.emit();
    assert_eq!(result["journal"]["status"], "committed");
    let service = f.service.lock().unwrap();
    assert!(service.state.runtime.unresolved_attempt.is_none());
    assert_eq!(service.state.work_origins.len(), 4096);
    assert!(
        !service
            .state
            .work_origins
            .contains_key("11111111111111111111111111111111")
    );
    drop(service);
    let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
    assert!(source.observe_work_request(&f.action).is_err());
}
