//! WorkAdapter against the ACTUAL `cogletd` subprocess (native engine, compiled
//! wat guest, pinned intent catalog) and a real on-disk Store/Authority.
//! Synthetic data only. Build the daemon first:
//! `cargo build -p coglet-runtime --features native-engine --bin cogletd`
//! (uses `$COGLETD`, else `$CARGO_TARGET_DIR/debug/cogletd`, else `target/debug`).
#![cfg(unix)]
use coglet_hub::{
    Store,
    memory_boundary::Witness,
    work_adapter::{AdapterConfig, UnixSurfaceLink, WorkAdapter},
    work_router::{WitnessPin, WorkClock, WorkLink, WorkRole},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v1.json");
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EXEC: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOW: WorkClock = WorkClock {
    unix_s: Some(100),
    logical_us: Some(100),
};

fn cogletd() -> PathBuf {
    if let Ok(p) = std::env::var("COGLETD") {
        return p.into();
    }
    let t = std::env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let p = t.join("debug/cogletd");
    assert!(p.exists(), "build cogletd with native-engine first: {p:?}");
    p
}
fn digest_hex(b: &[u8]) -> String {
    coglet_runtime::digest(b)
}

struct Node {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: Store,
    witness: Witness,
}
/// Authenticated runtime for `coglet`: enrolled hub, exact scope/grant, signed delegation.
fn node(coglet: &SecretKey) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let target = format!("coglet:{}", coglet.public());
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(target.clone()),
        generation: 5,
        expires: u64::MAX,
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let sig = coglet.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":coglet.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
    Node {
        _dir: dir,
        path,
        store,
        witness: Witness {
            hub,
            device,
            target,
            scope,
            grant,
            delegation_generation: 4,
        },
    }
}

fn request(face_owner: &str, id: &str) -> Value {
    json!({"request":id,"owner":face_owner,"executor":EXEC,"turn":"11".repeat(16),
        "call":id,"epoch":1,"deadline":5_000_000u64,"kind":"ask","text":"synthetic question"})
}

/// Real compiled Wasm guest: on its first wake it emits exactly one fixed
/// `intent.request` action through `coglet_v0.emit` (no model, no private data).
fn guest(action: &Value) -> Vec<u8> {
    let raw = coglet_runtime::cbor(action).unwrap();
    let esc: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
    wat::parse_str(format!(
        "(module (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
         (memory (export \"memory\") 1 2) (data (i32.const 0) \"{esc}\")
         (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
         (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32)
           i32.const 0 i32.const {} call $emit drop i32.const 0))",
        raw.len()
    ))
    .unwrap()
}

fn setup(coglet: &str, wasm: &[u8], action: &Value) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(coglet);
    s["manifest"]["subscriptions"] = json!(["intent.report"]);
    s["manifest"]["required_capabilities"] = json!(["intent.request"]);
    s["manifest"]["exclusive_outputs"] = json!([]);
    s["manifest"]["budgets"] = json!({"compute":100_000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1",
        "memory_pages":2,"wall_time_us":500_000,"max_events":16,"host_bytes":1_000_000});
    s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(wasm));
    let raw = hex::decode(
        s["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut prov: Value = coglet_types_current::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    prov["rewritten_sha256"] = json!(digest_hex(wasm));
    s["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(coglet_runtime::cbor(&prov).unwrap()));
    s["initial_actions"] = json!([action]);
    s["initial_effect_ids"]["actions"] = json!([action["id"]]);
    s["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
    s["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
    s["native_schedule"] = json!({"trace_id":s["inputs"]["trace_id"],"seed":7,"runtime_bytes":8_388_608,"stack_bytes":65_536});
    s
}

struct Daemon {
    dir: tempfile::TempDir,
    child: Option<Child>,
}
impl Daemon {
    fn start(coglet: &str, setup: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::create_dir_all(p("sock")).unwrap();
        std::fs::set_permissions(
            p("sock"),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(
            p("binding.json"),
            serde_json::to_vec(&json!({"surface":SURFACE,"permitted_coglets":[coglet]})).unwrap(),
        )
        .unwrap();
        std::fs::write(p("setup.json"), serde_json::to_vec(setup).unwrap()).unwrap();
        std::fs::write(p("catalog.json"), CATALOG).unwrap();
        let child = Command::new(cogletd())
            .arg("--surface-service-socket")
            .arg(p("sock/control"))
            .arg(p("binding.json"))
            .arg(unsafe { libc::geteuid() }.to_string())
            .arg(p("state.wal"))
            .arg(p("setup.json"))
            .arg("--trusted-extension-catalog")
            .arg(p("catalog.json"))
            .arg(digest_hex(CATALOG))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            dir,
            child: Some(child),
        }
    }
    fn connect(&mut self) -> UnixSurfaceLink {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(s) =
                std::os::unix::net::UnixStream::connect(self.dir.path().join("sock/control"))
            {
                return UnixSurfaceLink(s);
            }
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "daemon exited"
            );
            assert!(Instant::now() < deadline, "daemon startup timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            c.wait().unwrap();
        }
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
fn origin_request_from_compiled_guest_through_actual_cogletd_is_admitted_then_report_event_delivered()
 {
    let face_key = SecretKey::generate();
    let mut face = node(&face_key);
    let coglet = face.witness.target.clone();
    let owner = format!("coglet:{}", "0b".repeat(32));
    let id = "5".repeat(32);
    let req = request(&owner, &id);
    let action = json!({"coglet":coglet,"id":"7".repeat(32),"capability":"intent.request","args":req,
        "deadline":50_000_000u64,"correlation_id":"8".repeat(32)});
    let setup = setup(&coglet, &guest(&action), &action);

    let hub = || format!("hub:{}", SecretKey::generate().public());
    let link = WorkLink {
        role: WorkRole::Origin,
        household: "7".repeat(32),
        local_router: hub(),
        remote_router: hub(),
        origin: coglet.clone(),
        owner: owner.clone(),
        executor: EXEC.into(),
        send_actor: "a1".repeat(32),
        send_ticket: None,
        recv_actor: "b2".repeat(32),
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&face.witness),
    };
    face.store.work_router_pin_link(&link).unwrap();

    let mut d = Daemon::start(&coglet, &setup);
    let w = Witness {
        hub: face.witness.hub,
        device: face.witness.device,
        target: face.witness.target.clone(),
        scope: face.witness.scope.clone(),
        grant: face.witness.grant.clone(),
        delegation_generation: face.witness.delegation_generation,
    };
    let mut adapter = WorkAdapter::new(
        AdapterConfig {
            role: WorkRole::Origin,
            surface: SURFACE.into(),
            coglet: coglet.clone(),
            witness: w,
            grant_expires: 100_000_000,
            start_seq: 1,
        },
        d.connect(),
    )
    .unwrap();
    adapter.negotiate(1000).unwrap();
    // The daemon wakes the guest, which emits `intent.request`; the adapter
    // admits it into the durable WorkRouter under the pinned Witness.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut handled = 0;
    while handled == 0 {
        assert!(
            Instant::now() < deadline,
            "no guest action reached the adapter"
        );
        handled += adapter
            .pump(&mut face.store, 4, Duration::from_millis(200), || NOW)
            .unwrap();
    }
    assert_eq!(
        face.store
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    // Local Face cancellation before dispatch is a durable terminal; the adapter
    // then discloses it as an ordinary granted `intent.report` event.
    let cancel = json!({"request":id,"owner":owner,"executor":EXEC,"turn":req["turn"],
        "call":id,"epoch":1,"deadline":5_000_000u64});
    face.store
        .work_router_cancel(&face.witness, &cancel, &NOW)
        .unwrap();
    let report = adapter
        .deliver_report(&mut face.store, &id, true, &NOW)
        .unwrap();
    assert_eq!(report["status"], "cancelled");
    assert_eq!(adapter.seq(), 3, "action.outcome event + report event");
    adapter.barrier(1500).unwrap();
    d.stop();
    let _ = &face.path;
    let state = coglet_runtime::DurableStore::open(&d.dir.path().join("state.wal"))
        .unwrap()
        .state()
        .unwrap()
        .clone();
    // The daemon durably admitted both adapter events under the granted source.
    assert_eq!(state["surface_sequences"][SURFACE][0], 2, "{state}");
}
