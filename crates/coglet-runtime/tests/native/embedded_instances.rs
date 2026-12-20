//! Actual exported C-pointer calls: independent bindings, WALs, native guests,
//! lifecycle and panic fences. Co-residency does not promise parallel WAMR calls.
#[cfg(feature = "native-engine")]
use coglet_runtime::{DurableStore, digest};
use coglet_runtime::{
    cbor,
    ffi::{CogletRuntimeInstance, CogletSurfaceLink},
};
use serde_json::{Value, json};
use std::{
    ptr,
    time::{Duration, Instant},
};

// Only pointers cross this boundary; both Rust types are opaque to C.
#[allow(improper_ctypes)]
unsafe extern "C" {
    fn coglet_runtime_instance_create(
        config: *const u8,
        n: usize,
        out: *mut *mut CogletRuntimeInstance,
    ) -> i32;
    fn coglet_runtime_instance_start(
        instance: *mut CogletRuntimeInstance,
        config: *const u8,
        n: usize,
    ) -> i32;
    fn coglet_runtime_instance_status(instance: *mut CogletRuntimeInstance) -> i32;
    fn coglet_runtime_instance_stop(instance: *mut CogletRuntimeInstance) -> i32;
    fn coglet_runtime_instance_destroy(instance: *mut CogletRuntimeInstance) -> i32;
    fn coglet_surface_open_instance(
        instance: *mut CogletRuntimeInstance,
        abi: u32,
        out: *mut *mut CogletSurfaceLink,
    ) -> i32;
    fn coglet_surface_send(link: *mut CogletSurfaceLink, cbor: *const u8, n: usize) -> i32;
    fn coglet_surface_recv(
        link: *mut CogletSurfaceLink,
        out: *mut u8,
        cap: usize,
        n: *mut usize,
    ) -> i32;
    fn coglet_surface_close(link: *mut CogletSurfaceLink);
    #[cfg(feature = "ffi-test-hooks")]
    fn coglet_runtime_instance_test_panic(instance: *mut CogletRuntimeInstance) -> i32;
}
#[cfg(feature = "native-engine")]
const RAW: &[u8] = include_bytes!("../../examples/trusted-extension-catalog.json");
fn coglet(i: usize) -> String {
    format!("coglet:{}", ["a", "c"][i].repeat(64))
}
fn surface(i: usize) -> String {
    format!("surface:{}", ["b", "d"][i].repeat(64))
}
struct Instance(*mut CogletRuntimeInstance);
impl Instance {
    fn new(i: usize) -> Self {
        let raw =
            serde_json::to_vec(&json!({"surface":surface(i),"permitted_coglets":[coglet(i)]}))
                .unwrap();
        let mut out = ptr::null_mut();
        assert_eq!(
            unsafe { coglet_runtime_instance_create(raw.as_ptr(), raw.len(), &mut out) },
            0
        );
        assert!(!out.is_null());
        Self(out)
    }
    fn start(&self, config: &Value) -> i32 {
        let raw = serde_json::to_vec(config).unwrap();
        unsafe { coglet_runtime_instance_start(self.0, raw.as_ptr(), raw.len()) }
    }
    fn status(&self) -> i32 {
        unsafe { coglet_runtime_instance_status(self.0) }
    }
    fn stop(&self) -> i32 {
        unsafe { coglet_runtime_instance_stop(self.0) }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        assert_eq!(unsafe { coglet_runtime_instance_destroy(self.0) }, 0);
    }
}
struct Link(*mut CogletSurfaceLink);
impl Drop for Link {
    fn drop(&mut self) {
        unsafe { coglet_surface_close(self.0) }
    }
}
impl Link {
    fn open(instance: &Instance) -> Self {
        let mut out = ptr::null_mut();
        assert_eq!(
            unsafe { coglet_surface_open_instance(instance.0, 1, &mut out) },
            0
        );
        assert!(!out.is_null());
        Self(out)
    }
    fn send(&mut self, kind: &str, body: Value) -> i32 {
        let raw = cbor(&json!({"type":kind,"body":body})).unwrap();
        unsafe { coglet_surface_send(self.0, raw.as_ptr(), raw.len()) }
    }
    fn send_ok(&mut self, kind: &str, body: Value) {
        assert_eq!(self.send(kind, body), 0, "send {kind}");
    }
    fn hello(&mut self, i: usize) -> i32 {
        self.send("hello", json!({"surface":surface(i),"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}))
    }
    fn recv(&mut self, kind: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "waiting for {kind}");
            let mut n = 123;
            let status = unsafe { coglet_surface_recv(self.0, ptr::null_mut(), 0, &mut n) };
            if status == 1 {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            assert_eq!(status, 2, "recv {kind}");
            let mut raw = vec![0; n];
            assert_eq!(
                unsafe { coglet_surface_recv(self.0, raw.as_mut_ptr(), raw.len(), &mut n) },
                0
            );
            let message: Value = coglet_types::decode_profile(&raw)
                .unwrap()
                .deserialized()
                .unwrap();
            if message["type"] == kind {
                return message;
            }
            assert_eq!(message["type"], "health", "unexpected frame {message}");
        }
    }
    #[cfg(feature = "ffi-test-hooks")]
    fn assert_fenced(&self) {
        let mut n = 123;
        assert_eq!(
            unsafe { coglet_surface_recv(self.0, ptr::null_mut(), 0, &mut n) },
            -2
        );
        assert_eq!(n, 0);
    }
}
fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}

#[test]
fn instance_null_errors_and_output_clearing() {
    unsafe {
        let mut instance = ptr::dangling_mut();
        assert_eq!(
            coglet_runtime_instance_create(ptr::null(), 0, &mut instance),
            -1
        );
        assert!(instance.is_null());
        instance = ptr::dangling_mut();
        assert_eq!(
            coglet_runtime_instance_create(b"x".as_ptr(), 1, &mut instance),
            -1
        );
        assert!(instance.is_null());
        assert_eq!(
            coglet_runtime_instance_create(ptr::null(), 0, ptr::null_mut()),
            -1
        );
        assert_eq!(coglet_runtime_instance_status(ptr::null_mut()), -1);
        assert_eq!(
            coglet_runtime_instance_start(ptr::null_mut(), ptr::null(), 0),
            -1
        );
        assert_eq!(coglet_runtime_instance_stop(ptr::null_mut()), -1);
        assert_eq!(coglet_runtime_instance_destroy(ptr::null_mut()), 0);
        let mut link = ptr::dangling_mut();
        assert_eq!(
            coglet_surface_open_instance(ptr::null_mut(), 1, &mut link),
            -1
        );
        assert!(link.is_null());
        let owner = Instance::new(0);
        link = ptr::dangling_mut();
        assert_eq!(coglet_surface_open_instance(owner.0, 99, &mut link), -1);
        assert!(link.is_null());
        assert_eq!(
            coglet_surface_open_instance(owner.0, 1, ptr::null_mut()),
            -1
        );
        assert_eq!(coglet_runtime_instance_start(owner.0, ptr::null(), 0), -1);
        assert_eq!(owner.status(), 1);
        // Even negotiation-only links retain the owner until close.
        let link = Link::open(&owner);
        assert_eq!(owner.stop(), 1);
        assert_eq!(coglet_runtime_instance_destroy(owner.0), 1);
        drop(link);
        assert_eq!(owner.stop(), 0);
    }
}

#[test]
fn instance_service_lifecycle_wrong_binding_and_stop_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let a = Instance::new(0);
    let b = Instance::new(1);
    let config = |i| {
        let mut s = setup();
        s["manifest"]["id"] = json!(coglet(i));
        json!({"wal":dir.path().join(format!("{i}.wal")),"setup":s})
    };
    let ca = config(0);
    let cb = config(1);
    assert_eq!(a.start(&ca), 0);
    assert_eq!(b.start(&cb), 0);
    assert_eq!(a.start(&ca), -1);
    let duplicate = Instance::new(0);
    assert_eq!(duplicate.start(&ca), -2, "WAL ownership remains exclusive");
    assert_eq!(duplicate.status(), 1);
    let mut la = Link::open(&a);
    let mut lb = Link::open(&b);
    // Cross-owner hello is refused through the actual wire boundary.
    assert_eq!(la.hello(1), 0);
    assert!(la.recv("error").to_string().contains("unauthenticated"));
    drop(la);
    la = Link::open(&a);
    assert_eq!(la.hello(0), 0);
    la.recv("hello_reply");
    assert_eq!(lb.hello(1), 0);
    lb.recv("hello_reply");
    assert_eq!(a.stop(), 1);
    assert_eq!(unsafe { coglet_runtime_instance_destroy(a.0) }, 1);
    drop(la);
    assert_eq!(a.stop(), 0);
    assert_eq!(a.status(), 1);
    assert_eq!(b.status(), 0);
    lb.send_ok(
        "health",
        json!({"state":"ready","clock":1400,"pending":0,"correlation_id":"9".repeat(32)}),
    );
    lb.recv("health");
    assert_eq!(a.start(&ca), 0);
    assert_eq!(b.status(), 0);
    let mut la = Link::open(&a);
    assert_eq!(la.hello(0), 0);
    la.recv("hello_reply");
}

#[cfg(feature = "ffi-test-hooks")]
#[test]
fn instance_panic_fences_are_owner_scoped_and_other_stops_cannot_clear_them() {
    let dir = tempfile::tempdir().unwrap();
    let a = Instance::new(0);
    let b = Instance::new(1);
    let configs = [0, 1].map(|i| {
        let mut s = setup();
        s["manifest"]["id"] = json!(coglet(i));
        json!({"wal":dir.path().join(format!("{i}.wal")),"setup":s})
    });
    assert_eq!(a.start(&configs[0]), 0);
    assert_eq!(b.start(&configs[1]), 0);
    let mut la = Link::open(&a);
    let mut lb = Link::open(&b);
    assert_eq!(la.hello(0), 0);
    assert_eq!(lb.hello(1), 0); // ready output must not leak
    assert_eq!(unsafe { coglet_runtime_instance_test_panic(a.0) }, -2);
    la.assert_fenced();
    assert_eq!(a.status(), -2);
    assert_eq!(b.status(), 0);
    lb.recv("hello_reply");
    assert_eq!(b.stop(), 1);
    assert_eq!(a.stop(), 1);
    let mut refused = ptr::dangling_mut();
    assert_eq!(
        unsafe { coglet_surface_open_instance(a.0, 1, &mut refused) },
        -2
    );
    assert!(refused.is_null());
    assert_eq!(a.start(&configs[0]), -2);
    assert_eq!(unsafe { coglet_runtime_instance_test_panic(b.0) }, -2);
    drop(la);
    assert_eq!(a.stop(), 0);
    assert_eq!(b.status(), -2);
    lb.assert_fenced();
    // The legacy slot's stop must not clear an instance's uncertainty either.
    assert_eq!(coglet_runtime::ffi::coglet_runtime_stop(), 0);
    assert_eq!(b.status(), -2);
    assert_eq!(a.start(&configs[0]), 0);
    assert_eq!(b.status(), -2);
    drop(lb);
    assert_eq!(b.stop(), 0);
    assert_eq!(b.start(&configs[1]), 0);
    assert_eq!(a.status(), 0);
    assert_eq!(b.status(), 0);
    assert_eq!(coglet_runtime::ffi::coglet_runtime_test_panic(), -2);
    assert_eq!(a.stop(), 0);
    assert_eq!(coglet_runtime::ffi::coglet_runtime_status(), -2);
    assert_eq!(b.status(), 0);
    assert_eq!(coglet_runtime::ffi::coglet_runtime_stop(), 0);
}

#[cfg(feature = "native-engine")]
fn game_capabilities(a: &Value) -> Value {
    let mut entries = Vec::new();
    for (name, resources) in a["entries"].as_object().unwrap() {
        let mut e = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
        for (op, spec) in a["operations"].as_object().unwrap() {
            if spec["entry"] != *name {
                continue;
            }
            let direction = spec["direction"].as_str().unwrap();
            e[match direction {
                "event" => "events",
                "read" => "reads",
                _ => "actions",
            }]
            .as_array_mut()
            .unwrap()
            .push(json!(op));
            e["schemas"][op] = spec[if direction == "read" {
                "output"
            } else {
                "input"
            }]
            .clone();
        }
        entries.push(e);
    }
    json!({"revision":1,"clock":1100,"entries":entries,"correlation_id":"2".repeat(32)})
}

#[cfg(feature = "native-engine")]
fn native_config(root: &std::path::Path, i: usize) -> Value {
    let action = json!({"coglet":coglet(i),"id":(["4","6"][i].repeat(32)),
        "capability":"game.move","args":{"tile":i+7},"deadline":50_000_000,
        "correlation_id":(["5","7"][i].repeat(32))});
    let bytes = cbor(&action).unwrap();
    let escaped: String = bytes.iter().map(|b| format!("\\{b:02x}")).collect();
    let wasm = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
        (memory (export "memory") 1 2) (data (i32.const 0) "{escaped}")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            i32.const 0 i32.const {} call $emit drop i32.const 0))"#,
        bytes.len()
    ))
    .unwrap();
    let mut s = setup();
    s["manifest"]["id"] = json!(coglet(i));
    s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let prov = hex::decode(
        s["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut prov: Value = coglet_types::decode_profile(&prov)
        .unwrap()
        .deserialized()
        .unwrap();
    prov["rewritten_sha256"] = json!(digest(&wasm));
    s["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(cbor(&prov).unwrap()));
    let budgets = &mut s["manifest"]["budgets"];
    budgets["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    budgets["compute"] = json!(100_000);
    budgets["memory_pages"] = json!(2);
    budgets["wall_time_us"] = json!(500_000);
    budgets["host_bytes"] = json!(1_000_000);
    s["manifest"]["subscriptions"] = json!(["game.observation"]);
    s["manifest"]["required_capabilities"] = json!(["game.move"]);
    s["manifest"]["exclusive_outputs"] = json!(["game.control"]);
    s["initial_actions"] = json!([]);
    s["initial_effect_ids"]["actions"] = json!([]);
    s["initial_timers"] = json!([]);
    s["initial_effect_ids"]["timers"] = json!([]);
    json!({"wal":root.join(format!("native-{i}.wal")),"setup":s,
        "native_schedule":{"trace_id":s["inputs"]["trace_id"],"seed":i+7,"runtime_bytes":8_388_608,"stack_bytes":65_536},
        "trusted_extension_catalog":{"json":std::str::from_utf8(RAW).unwrap(),"sha256":digest(RAW)}})
}

#[cfg(feature = "native-engine")]
#[test]
fn two_native_guests_keep_independent_bindings_wals_schedules_and_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let configs = [0, 1].map(|i| native_config(dir.path(), i));
    assert_ne!(
        configs[0]["setup"]["initial_files"],
        configs[1]["setup"]["initial_files"]
    );
    let a = Instance::new(0);
    let b = Instance::new(1);
    assert_eq!(a.start(&configs[0]), 0);
    assert_eq!(b.start(&configs[1]), 0);
    let mut links = [Link::open(&a), Link::open(&b)];
    let artifact: Value = serde_json::from_slice(RAW).unwrap();
    for (i, link) in links.iter_mut().enumerate() {
        assert_eq!(link.hello(i), 0);
        link.recv("hello_reply");
        link.send_ok("capabilities", game_capabilities(&artifact));
        link.send_ok("grants", json!({"epoch":1,"entries":[{"coglet":coglet(i),
            "operations":["game.state","game.tiles","game.observation","game.move","game.helper_spawn","game.highlight"],
            "resources":["game.control","game.helper","game.overlay"],"expires":100_000_000}],"correlation_id":"3".repeat(32)}));
    }
    // Both services and distinct native guests are resident before either wakes.
    for (i, link) in links.iter_mut().enumerate() {
        link.send_ok("event", json!({"source":surface(i),"kind":"game.observation","seq":1,"logical_time":1200,
            "payload":{"query_id":"8".repeat(32),"operation":"game.state","args":{},"value":{"paused":false},"revision":1,"world_generation":1,"grant_epoch":1},
            "correlation_id":"9".repeat(32)}));
        let action = link.recv("act")["body"]["action"].clone();
        assert_eq!(action["coglet"], coglet(i));
        assert_eq!(action["id"], ["4", "6"][i].repeat(32));
        assert_eq!(action["args"]["tile"], i + 7);
        link.send_ok(
            "accept",
            json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true}),
        );
    }
    let [la, mut lb] = links;
    drop(la);
    assert_eq!(a.stop(), 0);
    assert_eq!(b.status(), 0);
    assert_eq!(a.start(&configs[0]), 0); // recovery cannot invalidate B's existing link
    lb.send_ok(
        "health",
        json!({"state":"ready","clock":1400,"pending":0,"correlation_id":"e".repeat(32)}),
    );
    lb.recv("health");
    drop(lb);
    assert_eq!(a.stop(), 0);
    assert_eq!(b.stop(), 0);
    // Reopen each original retired WAL, not a copied still-owned snapshot.
    for (i, config) in configs.iter().enumerate() {
        let store =
            DurableStore::open_completed(std::path::Path::new(config["wal"].as_str().unwrap()))
                .unwrap();
        assert_eq!(store.records().len(), 1);
        let r = &store.records()[0];
        assert_eq!(r["status"], "committed");
        assert_eq!(r["engine"]["build"], coglet_engine_wamr::BUILD);
        assert!(r["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(r["events"][0]["source"], surface(i));
        assert_eq!(r["actions"][0]["coglet"], coglet(i));
        assert_eq!(r["actions"][0]["args"]["tile"], i + 7);
        assert_eq!(store.state().unwrap()["catalog_pin"], digest(RAW));
    }
}
