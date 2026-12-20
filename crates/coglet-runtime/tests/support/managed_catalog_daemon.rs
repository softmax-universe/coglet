//! Real managed daemon source-provisioning gate. No product APIs or live data.
use super::*;

fn two_namespace_guest(coglet: &str) -> (Vec<u8>, Value) {
    let actions = json!([
        {"coglet":coglet,"id":"a1".repeat(16),"correlation_id":"a1".repeat(16),"capability":"home.move","args":{"tile":7},"deadline":1_000_000_000_000u64},
        {"coglet":coglet,"id":"a2".repeat(16),"correlation_id":"a2".repeat(16),"capability":"feature.move","args":{"tile":8},"deadline":1_000_000_000_000u64}
    ]);
    let (mut data, mut calls) = (String::new(), String::new());
    for (i, action) in actions.as_array().unwrap().iter().enumerate() {
        let raw = coglet_runtime::cbor(action).unwrap();
        let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
        let ptr = i * 2048;
        data.push_str(&format!("(data (i32.const {ptr}) \"{escaped}\")"));
        calls.push_str(&format!(
            "i32.const {ptr} i32.const {} call $emit drop ",
            raw.len()
        ));
    }
    let wasm = wat::parse_str(format!(
        "(module (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
        (memory (export \"memory\") 1 2) {data}
        (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
        (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) {calls} i32.const 0))"
    ))
    .unwrap();
    (wasm, actions)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn managed_catalog_set_daemon_signed_install_sigkill_recovery_and_source_refusal() {
    tokio::time::timeout(Duration::from_secs(180), async {
        let trace = "68".repeat(16);
        let mut rig = Rig::new(0x68, &trace, None).await;
        let raw = include_str!("../../examples/trusted-extension-catalog.json");
        let home = raw.replace("game", "home");
        let feature = raw.replace("game", "feature");
        let pins = json!([
            {"json":home,"sha256":hash(home.as_bytes())},
            {"json":feature,"sha256":hash(feature.as_bytes())}
        ]);
        rig.config["targets"][&rig.coglet]["trusted_extension_catalogs"] = pins.clone();
        rig.config["catalog"] = json!([{"events":[],"reads":[],"actions":["home.move","feature.move"],"exclusive":["home.control","feature.control"]}]);
        rig.config["grants"]["operations"] = json!(["home.move","feature.move"]);
        rig.config["grants"]["resources"] = json!(["home.control","feature.control"]);
        rig.write_config();
        let mut child = Daemon::spawn(&rig.config_path, &rig.root.join("catalog-first.log"));
        let s = rig.connect(&mut child).await;
        let (wasm, actions) = two_namespace_guest(&rig.coglet);
        let mut code = files(&rig.coglet, &wasm, 100_000, None);
        let mut manifest: Value = serde_json::from_slice(&hex::decode(&code["manifest.json"]).unwrap()).unwrap();
        manifest["required_capabilities"] = json!(["home.move","feature.move"]);
        manifest["exclusive_outputs"] = json!(["home.control","feature.control"]);
        code.insert("manifest.json".into(),hex::encode(serde_json::to_vec(&manifest).unwrap()));
        let started = bring_up(&mut rig, &s, code).await;
        let record: Value = serde_json::from_str(&started.record).unwrap();
        assert_eq!(record["status"],"committed","{record}");
        assert_eq!(record["code_hash"],hash(&wasm));
        assert_eq!(record["actions"],actions,"both trusted namespaces must resolve inside the native handler");
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        let mut child = rig.restart(child, "catalog-restart.log").await;
        let s = rig.connect(&mut child).await;
        assert_eq!(rig.status(&s).await["live_tree"], started.tree);
        let id = started.install["request"]["correlation_id"].as_str().unwrap();
        assert_eq!(rig.terminal(&s, id).await, started.install["reply"]["result"]);
        assert_eq!(rig.read(&s, &format!("@step/{}",started.step)).await, started.record);
        child.kill();
        tokio::time::timeout(Duration::from_secs(50), async {
            while rig.hub.session(rig.device).await.is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("killed catalog daemon transport retired");
        {
            let wal = coglet_runtime::DurableStore::open_completed(&rig.wal()).unwrap();
            let state = wal.state().unwrap();
            assert_eq!(state["managed"]["identity"]["config"]["trusted_extension_catalogs"],
                json!({"profile":"surface-0.1","pins":[hash(home.as_bytes()),hash(feature.as_bytes())]}));
            // Existing compose order is canonical namespace/pin, NOT local input order.
            assert_eq!(state["catalog_pin"],hash(format!("coglet-catalog-set-v1:{},{}",hash(feature.as_bytes()),hash(home.as_bytes())).as_bytes()));
        }
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(rig.wal()).unwrap().write_all(&[0,1]).unwrap();
        let before = std::fs::read(rig.wal()).unwrap();
        let baseline = rig.config.clone();
        for mutation in 0..3 {
            rig.config = baseline.clone();
            let target = &mut rig.config["targets"][&rig.coglet];
            match mutation {
                0 => target["trusted_extension_catalogs"].as_array_mut().unwrap().reverse(),
                1 => { target["trusted_extension_catalogs"].as_array_mut().unwrap().pop(); }
                2 => target["contract_profile"] = json!("surface-0.2"),
                _ => unreachable!(),
            }
            rig.write_config();
            let error = rig.refused_start(&format!("catalog-refused-{mutation}.log"));
            assert!(error.contains("installed target catalog set mismatch"),"{error}");
            assert_eq!(std::fs::read(rig.wal()).unwrap(),before);
        }
        rig.config = baseline;
        rig.write_config();
        let mut child = Daemon::spawn(&rig.config_path,&rig.root.join("catalog-restored.log"));
        let s = rig.connect(&mut child).await;
        assert_eq!(rig.read(&s,&format!("@step/{}",started.step)).await, started.record);
        assert_eq!(rig.terminal(&s,id).await,started.install["reply"]["result"]);
        child.kill();
    }).await.expect("bounded catalog daemon qualification");
}
