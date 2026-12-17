//! Cross-crate, normal-library proof: existing Store + Authority + native pump.
#![cfg(all(
    feature = "optimizer-operator",
    any(target_os = "linux", target_os = "macos")
))]
use coglet_hub::{Store, memory_boundary::Witness, runtime_entry::StoreEntryAuthority};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use coglet_runtime::{
    DurableStore, NativeSchedule, RuntimeEntryAuthority, RuntimeService, SurfaceBinding,
    SurfaceSession, cbor, digest,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::Duration;

const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
static NATIVE: Mutex<()> = Mutex::new(());
struct ObserveGate {
    inner: StoreEntryAuthority,
    entered: std::sync::mpsc::Sender<()>,
}
impl RuntimeEntryAuthority for ObserveGate {
    fn with_current(
        &self,
        target: &str,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> coglet_runtime::Result<()> {
        self.entered.send(()).unwrap();
        self.inner.with_current(target, apply)
    }
}

#[test]
fn native_store_authority_waiting_for_wamr_is_not_an_entry_lease() {
    use coglet_engine::{Engine, GuestMemory, Host, Instance, Limits, StepBudget, StepInput};
    use coglet_engine_wamr::Wamr;
    use std::{sync::mpsc, thread, time::Instant};
    struct Hold {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }
    impl Host for Hold {
        fn call(
            &mut self,
            _: &str,
            _: &str,
            _: &[u64],
            _: &mut dyn GuestMemory,
            _: &mut StepBudget,
        ) -> coglet_engine::Result<u32> {
            self.entered.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(0)
        }
    }
    let _serial = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for revoke in [false, true] {
        let f = Fixture::new();
        let (entered, calls) = mpsc::channel();
        let service = f.service(Arc::new(ObserveGate {
            inner: f.provider(),
            entered,
        }));
        let mut session = f.session(&service);
        let wasm = wat::parse_str(
            r#"(module
            (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
            (memory (export "memory") 1 2)
            (func (export "_initialize") i32.const 0 i32.const 0 call $log drop)
            (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
            (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#,
        )
        .unwrap();
        let wamr = Wamr::interpreter();
        let limits = Limits {
            compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
            compute: 100_000,
            memory_pages: 2,
            host_bytes: 1_000_000,
            runtime_bytes: 8_388_608,
            stack_bytes: 65_536,
            deadline: Instant::now() + Duration::from_secs(20),
        };
        let module = wamr.load(&wasm, &limits).unwrap();
        let holder = wamr.instantiate(&module, limits).unwrap();
        let (holding, held) = mpsc::channel();
        let (release, released) = mpsc::channel();
        thread::scope(|scope| {
            let holder = scope.spawn(move || {
                holder.handle(
                    StepInput {
                        events: vec![0x80],
                        step: 0,
                        logical_time: 0,
                        seed: 0,
                    },
                    &mut Hold {
                        entered: holding,
                        release: released,
                    },
                )
            });
            held.recv_timeout(Duration::from_secs(5)).unwrap();
            let worker = scope.spawn(|| session.pump_dispatch(0));
            calls.recv_timeout(Duration::from_secs(5)).unwrap(); // timer preparation
            let premature_entry = calls.recv_timeout(Duration::from_millis(100)).is_ok();
            if revoke {
                f.revoke();
            }
            release.send(()).unwrap();
            assert_eq!(holder.join().unwrap().result, Ok(()));
            worker.join().unwrap().unwrap();
            assert!(
                !premature_entry,
                "SQL/WAL entry ran before WAMR acquisition"
            );
        });
        let locked = service.lock().unwrap();
        assert_eq!(locked.records().len(), usize::from(!revoke));
        assert_eq!(locked.queued(), usize::from(revoke));
        drop(locked);
        drop(session);
        drop(service);
        let wal = DurableStore::open_completed(&f.dir.path().join("runtime.wal")).unwrap();
        assert!(wal.state().unwrap()["runtime"]["unresolved_attempt"].is_null());
        assert_eq!(wal.records().len(), usize::from(!revoke));
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    operator: Arc<Authority>,
    witness: Witness,
    now: Arc<AtomicU64>,
    setup: Value,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let store = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let operator = Arc::new(Authority::open(&path).unwrap());
        let owner = SecretKey::from_bytes(&[1; 32]);
        let hub = SecretKey::from_bytes(&[2; 32]).public();
        let device = SecretKey::from_bytes(&[3; 32]).public();
        let target = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(target.clone()),
            generation: 7,
            expires: 1000,
        };
        operator.open_window(Duration::from_secs(60)).unwrap();
        let invite = operator
            .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        operator.enroll(hub, Some(&invite)).unwrap();
        operator.provision_scope(hub, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":13,"expires":1000,"methods":["hub.inbox"]});
        let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        let signed = json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())});
        operator
            .accept_delegation(hub, device, &target, &signed, || Some(10))
            .unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        let wasm = wat::parse_str(
            "(module (memory (export \"memory\") 1 2)
            (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
            (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))",
        )
        .unwrap();
        setup["manifest"]["id"] = json!(target);
        setup["manifest"]["subscriptions"] = json!([]);
        setup["manifest"]["required_capabilities"] = json!(["expression.set_expression"]);
        setup["manifest"]["exclusive_outputs"] = json!(["display.face"]);
        setup["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
        setup["manifest"]["budgets"]["compute"] = json!(100_000);
        setup["manifest"]["budgets"]["memory_pages"] = json!(2);
        setup["manifest"]["budgets"]["wall_time_us"] = json!(5_000_000);
        setup["manifest"]["budgets"]["host_bytes"] = json!(1_000_000);
        setup["initial_actions"] = json!([]);
        setup["initial_effect_ids"]["actions"] = json!([]);
        setup["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
        setup["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
        setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
        let raw = hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance: Value = coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        provenance["rewritten_sha256"] = json!(digest(&wasm));
        setup["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(cbor(&provenance).unwrap()));
        Self {
            dir,
            store,
            operator,
            witness: Witness {
                hub,
                device,
                target,
                scope,
                grant,
                delegation_generation: 13,
            },
            now: Arc::new(AtomicU64::new(10)),
            setup,
        }
    }
    fn provider(&self) -> StoreEntryAuthority {
        let w = &self.witness;
        let now = self.now.clone();
        StoreEntryAuthority::new(
            self.store.clone(),
            Witness {
                hub: w.hub,
                device: w.device,
                target: w.target.clone(),
                scope: w.scope.clone(),
                grant: w.grant.clone(),
                delegation_generation: w.delegation_generation,
            },
            Arc::new(move || Some(now.load(Ordering::SeqCst))),
        )
    }
    fn service(&self, provider: Arc<dyn RuntimeEntryAuthority>) -> Arc<Mutex<RuntimeService>> {
        let mut service =
            RuntimeService::open(&self.dir.path().join("runtime.wal"), &self.setup, 128).unwrap();
        service.bind_entry_authority(provider).unwrap();
        // Establish the real supervised epoch before negotiation; no timer commit.
        service.supervised_now().unwrap();
        service
            .enable_native(NativeSchedule {
                trace_id: self.setup["inputs"]["trace_id"].as_str().unwrap().into(),
                seed: 7,
                runtime_bytes: 8_388_608,
                stack_bytes: 65_536,
            })
            .unwrap();
        Arc::new(Mutex::new(service))
    }
    fn session(&self, service: &Arc<Mutex<RuntimeService>>) -> SurfaceSession {
        let mut session = SurfaceSession::with_service(
            SurfaceBinding::new(S.into(), vec![self.witness.target.clone()]).unwrap(),
            service.clone(),
        )
        .unwrap();
        for message in [
            json!({"type":"hello","body":{"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}}),
            json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}}),
            json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":self.witness.target,"operations":["expression.set_expression"],"resources":["display.face"],"expires":50_001_000}],"correlation_id":"3".repeat(32)}}),
        ] {
            assert_eq!(session.send(&cbor(&message).unwrap(), 0), 0);
        }
        session
    }
    fn revoke(&self) {
        self.operator
            .revoke_delegation(self.witness.hub, &self.witness.target)
            .unwrap();
    }
}

#[test]
fn store_entry_exact_target_generations_expiry_and_sql_free_recheck() {
    let f = Fixture::new();
    let mut store = f.store.lock().unwrap();
    let clock = || Some(f.now.load(Ordering::SeqCst));
    assert_eq!(
        store.with_runtime_entry_authority("coglet:wrong", &f.witness, &clock, |_| panic!(
            "wrong target entered"
        )),
        Err::<(), _>("permission_denied".into())
    );
    store
        .with_runtime_entry_authority(&f.witness.target, &f.witness, &clock, |recheck| {
            recheck()?;
            // Writer is held, but this gate does not query SQL or take Authority's
            // mutex. A second independent operator cannot mutate the current rows.
            f.now.store(1000, Ordering::SeqCst);
            assert_eq!(recheck(), Err("permission_denied".into()));
            f.now.store(9, Ordering::SeqCst);
            assert_eq!(recheck(), Err("permission_denied".into()));
            Ok(())
        })
        .unwrap();
    f.now.store(10, Ordering::SeqCst);
    let mut wrong = f.witness.grant.clone();
    wrong.generation += 1;
    let w = Witness {
        hub: f.witness.hub,
        device: f.witness.device,
        target: f.witness.target.clone(),
        scope: f.witness.scope.clone(),
        grant: wrong,
        delegation_generation: 13,
    };
    assert!(
        store
            .with_runtime_entry_authority(&w.target, &w, &clock, |_| Ok(()))
            .is_err()
    );
    drop(store);
    f.revoke();
    assert!(
        f.store
            .lock()
            .unwrap()
            .with_runtime_entry_authority(&f.witness.target, &f.witness, &clock, |_| Ok(()))
            .is_err()
    );
}

#[test]
fn current_timer_retention_refuses_revoke_without_wal_or_source_sequence_change() {
    let f = Fixture::new();
    let service = f.service(Arc::new(f.provider()));
    let before = std::fs::read(f.dir.path().join("runtime.wal")).unwrap();
    assert!(
        service.lock().unwrap().queue_due_timers(0).is_err(),
        "legacy path bypassed gate"
    );
    f.revoke();
    assert_eq!(
        RuntimeService::queue_due_timers_current(&service, 0),
        Err("permission_denied".into())
    );
    assert_eq!(service.lock().unwrap().queued(), 0);
    assert_eq!(
        std::fs::read(f.dir.path().join("runtime.wal")).unwrap(),
        before
    );
    drop(service);
    let wal = DurableStore::open_completed(&f.dir.path().join("runtime.wal")).unwrap();
    assert!(wal.records().is_empty());
    assert!(
        wal.state().unwrap()["router"]["queue"]
            .as_array()
            .is_none_or(|q| q.is_empty())
    );
}

struct CutAtEntry {
    inner: StoreEntryAuthority,
    calls: AtomicUsize,
    operator: Arc<Authority>,
    hub: iroh::EndpointId,
    target: String,
    store: Arc<Mutex<Store>>,
}
impl RuntimeEntryAuthority for CutAtEntry {
    fn with_current(
        &self,
        target: &str,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> coglet_runtime::Result<()> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
            // Preparation committed its due timer and released SQL/WAL. Revoke
            // at the actual engine-entry seam, not before initial admission.
            assert!(self.store.try_lock().is_ok());
            self.operator
                .revoke_delegation(self.hub, &self.target)
                .unwrap();
        }
        self.inner.with_current(target, apply)
    }
}

#[test]
fn native_entry_rechecks_current_store_after_timer_preparation() {
    let _serial = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let gate = Arc::new(CutAtEntry {
        inner: f.provider(),
        calls: AtomicUsize::new(0),
        operator: f.operator.clone(),
        hub: f.witness.hub,
        target: f.witness.target.clone(),
        store: f.store.clone(),
    });
    let service = f.service(gate.clone());
    let mut session = f.session(&service);
    session.pump_dispatch(0).unwrap();
    assert_eq!(gate.calls.load(Ordering::SeqCst), 2);
    let locked = service.lock().unwrap();
    assert_eq!(
        locked.queued(),
        1,
        "admitted timer was consumed by denied guest"
    );
    assert!(
        locked.records().is_empty(),
        "revoked guest actually executed"
    );
    drop(locked);
    drop(session);
    drop(service);
    let wal = DurableStore::open_completed(&f.dir.path().join("runtime.wal")).unwrap();
    assert!(wal.state().unwrap()["runtime"]["unresolved_attempt"].is_null());
    assert!(wal.records().is_empty());
}

#[test]
fn native_entry_current_store_positive_compiled_wasm_and_reopen() {
    let _serial = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let service = f.service(Arc::new(f.provider()));
    let mut session = f.session(&service);
    session.pump_dispatch(0).unwrap();
    assert_eq!(service.lock().unwrap().records().len(), 1);
    assert_eq!(service.lock().unwrap().queued(), 0);
    // Both Store and independent Authority writers are available after entry.
    assert!(f.store.try_lock().is_ok());
    f.revoke();
    drop(session);
    drop(service);
    let wal = DurableStore::open_completed(&f.dir.path().join("runtime.wal")).unwrap();
    assert_eq!(wal.records()[0]["status"], "committed");
    assert!(wal.records()[0]["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(wal.records()[0]["events"][0]["kind"], "runtime.timer");
}
