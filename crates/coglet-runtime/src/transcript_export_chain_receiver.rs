//! Authenticated receiver admission/WAL followed by actual WAMR/WASI observation.
#![cfg(feature = "native-engine")]
use super::*;
use crate::NativeEngine;
use crate::device::{DeviceConfig, DeviceHandler, TargetPin};
use coglet_proto::authority::{Authority, Scope};
use std::{collections::BTreeMap, path::Path};

/// Locally seed a signed install; exercise the production authenticated inbox path.
#[allow(clippy::too_many_arguments)]
pub(super) async fn observe_stored_event(
    root: &Path,
    hub_key: &SecretKey,
    coglet_key: &SecretKey,
    device: iroh::EndpointId,
    hub_session: &Session,
    device_session: &Session,
    target: &str,
    stored: &Value,
) {
    let hub = hub_key.public();
    let actor = format!("hub:{hub}");
    let authority = Authority::open(root.join("receiver-authority.db")).unwrap();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(target.into()),
        expires: 1000,
        generation: 1,
    };
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority
        .provision_scope(
            hub,
            &Scope {
                actor: actor.clone(),
                ticket: None,
            },
            &grant,
        )
        .unwrap();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),
        "coglet":target,"generation":1,"expires":1000,"methods":["hub.inbox"]});
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),
        "signature":hex::encode(coglet_key.sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub, device, target, &proof, || Some(1))
        .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(target);
    setup["manifest"]["subscriptions"] = json!([]);
    setup["manifest"]["required_capabilities"] = json!([]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["inputs"]["coglet"] = json!(target);
    setup["inputs"]["grants"] = json!([]);
    setup["inputs"]["events"] = json!([]);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let expected = format!(
        "{}\n",
        json!({"id":"55".repeat(16),"index":0,"sender":stored["source"],"event":stored})
    );
    let code = inbox_observer_wasm(expected.len());
    let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000,
        "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
    setup["manifest"]["budgets"] = budgets.clone();
    setup["inputs"]["budgets"] = budgets.clone();
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
    let mut provenance = crate::profile_codec::decode_build_record(
        &hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    provenance["rewritten_sha256"] = json!(crate::digest(&code));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(crate::cbor(&provenance).unwrap()));
    let config = DeviceConfig {
        hub,
        device,
        wal_root: root.join("receiver-wal"),
        quarantine: root.join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            target.into(),
            TargetPin {
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                trace_archive: None,
                manage: Default::default(),
                grant_generation: 1,
                delegation_generation: 1,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    let wal = config
        .wal_root
        .join(crate::digest(target.as_bytes()))
        .join("state.wal");
    std::fs::create_dir_all(wal.parent().unwrap()).unwrap();
    let statement = json!({"purpose":"hub-ref","hub":hub.to_string(),"coglet":target,
        "ref":"refs/heads/hub","old":null,"new":"a".repeat(40),"archive_sha256":"0".repeat(64),"generation":1});
    let install = json!({"live_commit":"a".repeat(40),"delegation":proof,"initial":{
        "statement":statement,"signer":hub.to_string(),
        "signature":hex::encode(hub_key.sign(&signing::preimage("hub-ref", &statement).unwrap()).to_bytes())}});
    {
        let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
        service.managed_install(&install, &"33".repeat(16)).unwrap();
    }
    let handler = Arc::new(
        DeviceHandler::new(
            config,
            authority,
            root.join("unused-validator"),
            Arc::new(|| Some(1)),
        )
        .unwrap(),
    );
    let serving = tokio::spawn(device_session.clone().serve(handler.clone()));
    // Inbox sender preserves the original event source; actor authorizes the relay.
    let sender = stored["source"].as_str().unwrap();
    let request = json!({"method":"hub.inbox","target":target,"timeout_ms":10000,
        "correlation_id":"44".repeat(16),"params":{"actor":actor,"message":{
            "id":"55".repeat(16),"sender":sender,"event":stored}}});
    let reply = hub_session.request(request.clone()).await.unwrap();
    assert_eq!(
        reply["result"]["state"], "applied",
        "authenticated receiver: {reply}"
    );
    assert_eq!(
        hub_session.request(request).await.unwrap(),
        reply,
        "original-ID retry"
    );
    let shared = handler.share_service(target).unwrap();
    {
        let mut service = shared.lock().unwrap();
        assert_eq!(service.queued(), 1);
        service.managed_start().unwrap();
        let mut guest = NativeEngine::new(code, &budgets, 8_388_608, 65_536).unwrap();
        let result = service
            .run_next(&setup["inputs"], &mut guest)
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed", "{result}");
        assert_eq!(result["journal"]["events"].as_array().unwrap().len(), 1);
        assert_eq!(result["journal"]["events"][0]["kind"], "runtime.inbox");
        assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
        // These are the bytes the compiled guest read and wrote through WASI,
        // not a Rust-side observation of the host-owned inbox snapshot.
        let observed_bytes = hex::decode(
            service
                .state
                .runtime
                .files
                .files()
                .get("/logs/stdout")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(observed_bytes, expected.as_bytes());
        let observed: Value = serde_json::from_slice(&observed_bytes).unwrap();
        assert_eq!(observed["event"], *stored);
        assert_eq!(observed["index"], 0);
        assert_eq!(observed["sender"], sender);
        assert_eq!(observed["id"], "55".repeat(16));
        assert_eq!(service.queued(), 0);
    }
    serving.abort();
    let _ = serving.await;
}

/// The witness is copied from the WASI read buffer, never embedded expected bytes.
/// Any failed open/read/write or wrong line length traps the compiled guest.
fn inbox_observer_wasm(n: usize) -> Vec<u8> {
    assert!(n < 16_384, "fixture inbox must fit the guest read buffer");
    wat::parse_str(format!(
        r#"(module
        (import "wasi_snapshot_preview1" "path_open"
            (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "fd_read"
            (func $read (param i32 i32 i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "fd_write"
            (func $write (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1 2)
        (data (i32.const 1024) "inbox.jsonl")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 32768)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            ;; fd 4 is the sandbox's /data preopen; inbox is host-owned.
            i32.const 4 i32.const 0 i32.const 1024 i32.const 11 i32.const 0
            i64.const 2 i64.const 0 i32.const 0 i32.const 32 call $open
            if unreachable end
            i32.const 40 i32.const 4096 i32.store
            i32.const 44 i32.const {capacity} i32.store
            i32.const 32 i32.load i32.const 40 i32.const 1 i32.const 48 call $read
            if unreachable end
            i32.const 48 i32.load i32.const {n} i32.ne if unreachable end
            ;; Stdout contains exactly the bytes observed inside this guest.
            i32.const 44 i32.const 48 i32.load i32.store
            i32.const 1 i32.const 40 i32.const 1 i32.const 52 call $write
            if unreachable end
            i32.const 52 i32.load i32.const {n} i32.ne if unreachable end
            i32.const 0))"#,
        capacity = n + 1,
    ))
    .unwrap()
}
