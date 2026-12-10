//! Real receiver admission/WAL and an explicitly mock guest, not Wasm qualification.
use super::*;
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
        let mut guest = InboxObservingMockGuest {
            observed: None,
            inner: MockEngine::new(setup["guest_script"].clone()),
        };
        let result = service
            .run_next(&setup["inputs"], &mut guest)
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed", "{result}");
        let observed = guest.observed.unwrap();
        assert_eq!(observed["event"], *stored);
        assert_eq!(observed["index"], 0);
        assert_eq!(observed["sender"], sender);
        assert_eq!(observed["id"], "55".repeat(16));
        assert_eq!(service.queued(), 0);
    }
    serving.abort();
    let _ = serving.await;
}

/// Reads only the guest-visible snapshot supplied at actual Engine::execute entry.
/// The mock delegates accounting/termination to the standard conformance engine.
struct InboxObservingMockGuest {
    observed: Option<Value>,
    inner: MockEngine,
}
impl Engine for InboxObservingMockGuest {
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        assert_eq!(inputs["events"].as_array().unwrap().len(), 1);
        assert_eq!(inputs["events"][0]["kind"], "runtime.inbox");
        let bytes = hex::decode(host.files.files().get("/data/inbox.jsonl").unwrap()).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        self.observed = Some(lines[0].clone());
        self.inner.execute(inputs, host)
    }
}
