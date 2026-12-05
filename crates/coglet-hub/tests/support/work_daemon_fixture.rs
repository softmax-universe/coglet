//! WorkAdapter against the ACTUAL `cogletd` subprocess (native engine, compiled
//! wat guest, pinned intent catalog) and a real on-disk Store/Authority.
//! Synthetic data only. Build the daemon first:
//! `cargo build -p coglet-runtime --features native-engine --bin cogletd`
//! (uses `$COGLETD`, else `$CARGO_TARGET_DIR/debug/cogletd`, else `target/debug`).
#![cfg(unix)]
use super::probe::UnixSurfaceLink;
use coglet_hub::{Store, memory_boundary::Witness, work_router::WorkClock};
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

pub(crate) const CATALOG: &[u8] =
    include_bytes!("../../../../spec/catalogs/intent.catalog.v1.json");
pub(crate) const SURFACE: &str =
    "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const EXEC: &str =
    "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const NOW: WorkClock = WorkClock {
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

pub(crate) struct Node {
    _dir: tempfile::TempDir,
    pub(crate) path: PathBuf,
    pub(crate) store: Store,
    pub(crate) witness: Witness,
}
/// Authenticated runtime for `coglet`: enrolled hub, exact scope/grant, signed delegation.
pub(crate) fn node(coglet: &SecretKey) -> Node {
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

pub(crate) fn request(face_owner: &str, id: &str) -> Value {
    json!({"request":id,"owner":face_owner,"executor":EXEC,"turn":"11".repeat(16),
        "call":id,"epoch":1,"deadline":5_000_000u64,"kind":"ask","text":"synthetic question"})
}

/// Real compiled Wasm guest: on its first wake it emits exactly one fixed
/// `intent.request` action through `coglet_v0.emit` (no model, no private data).
pub(crate) fn guest(action: &Value) -> Vec<u8> {
    let raw = coglet_runtime::cbor(action).unwrap();
    let esc: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
    wat::parse_str(format!(
        "(module (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
         (memory (export \"memory\") 1 2) (data (i32.const 0) \"{esc}\")
         (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
         (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32)
           local.get 2 i64.eqz if i32.const 0 i32.const {} call $emit drop end i32.const 0))",
        raw.len()
    ))
    .unwrap()
}

pub(crate) fn setup(coglet: &str, wasm: &[u8], action: &Value) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(coglet);
    s["manifest"]["subscriptions"] = if action["capability"] == "intent.complete" {
        json!(["intent.assign"])
    } else {
        json!(["intent.report"])
    };
    s["manifest"]["required_capabilities"] = json!([action["capability"]]);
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
    s["initial_actions"] = json!([]);
    s["initial_effect_ids"]["actions"] = json!([]);
    let _ = action; // No seeded action: only real guest emit can produce it.
    if action["capability"] == "intent.complete" {
        s["initial_timers"] = json!([]);
        s["initial_effect_ids"]["timers"] = json!([]);
    } else {
        s["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
        s["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
    }
    s["native_schedule"] = json!({"trace_id":s["inputs"]["trace_id"],"seed":7,"runtime_bytes":8_388_608,"stack_bytes":65_536});
    s
}

/// Preserve original synthetic custody on failure, rather than deleting the
/// only evidence of an installed-path refusal during panic unwinding.
pub(crate) struct EvidenceDir(tempfile::TempDir);
impl EvidenceDir {
    pub(crate) fn new(dir: tempfile::TempDir) -> Self {
        Self(dir)
    }
}
impl std::ops::Deref for EvidenceDir {
    type Target = tempfile::TempDir;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Drop for EvidenceDir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.disable_cleanup(true);
            eprintln!(
                "retained installed-path failure custody: {}",
                self.0.path().display()
            );
        }
    }
}

/// Own/reap every installed hub even when a later assertion fails. This is
/// fixture process custody, not a production transport drain acknowledgment.
pub(crate) struct ChildGuard(pub(crate) Child);
impl std::ops::Deref for ChildGuard {
    type Target = Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub(crate) struct Daemon {
    pub(crate) dir: EvidenceDir,
    child: Option<Child>,
}
impl Daemon {
    pub(crate) fn start(coglet: &str, setup: &Value) -> Self {
        Self::start_with_sources(coglet, setup, &[])
    }
    pub(crate) fn start_with_sources(coglet: &str, setup: &Value, sources: &[&str]) -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let dir = tempfile::Builder::new()
            .prefix("coglet-d-")
            .tempdir_in(base)
            .unwrap();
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
        let mut command = Command::new(cogletd());
        command
            .arg("--surface-service-socket")
            .arg(p("sock/control"))
            .arg(p("binding.json"))
            .arg(unsafe { libc::geteuid() }.to_string())
            .arg(p("state.wal"))
            .arg(p("setup.json"))
            .arg("--trusted-extension-catalog")
            .arg(p("catalog.json"))
            .arg(digest_hex(CATALOG));
        for (i, source) in sources.iter().enumerate() {
            let binding = p(&format!("binding-{i}.json"));
            std::fs::write(
                &binding,
                serde_json::to_vec(&json!({"surface":source,"permitted_coglets":[coglet]}))
                    .unwrap(),
            )
            .unwrap();
            command
                .arg("--additional-surface-binding")
                .arg(p(&format!("sock/source-{i}")))
                .arg(binding)
                .arg(unsafe { libc::geteuid() }.to_string());
        }
        let child = command
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(p("daemon.stderr.log")).unwrap())
            .spawn()
            .unwrap();
        Self {
            dir: EvidenceDir::new(dir),
            child: Some(child),
        }
    }
    pub(crate) fn connect(&mut self) -> UnixSurfaceLink {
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
    pub(crate) fn stop(&mut self) {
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
