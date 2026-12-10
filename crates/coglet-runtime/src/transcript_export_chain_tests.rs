//! Real authenticated Session -> Kernel storage, with Surface catalog/grant admission.
use super::*;
#[path = "transcript_export_chain_receiver.rs"]
mod receiver;
use crate::transcript_export::{Export, TranscriptExportPin};
use coglet_hub::{EventGrant, Kernel, Registration};
use coglet_proto::{
    authority::Grant,
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transcript_export_admitted_surface_kernel_disabled_privacy_and_revocation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("hub")).unwrap();
    let hub_key = SecretKey::generate();
    let hub = Endpoint::builder(presets::Minimal)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::generate())
        .bind()
        .await
        .unwrap();
    let key = SecretKey::generate();
    let target = format!("coglet:{}", key.public());
    let kernel = Kernel::open(&dir.path().join("hub"), hub.id(), Arc::new(|| Some(1))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(
            device.id(),
            Duration::from_secs(60),
            vec![Grant {
                method: "hub.events".into(),
                target: Some(target.clone()),
                expires: 1000,
                generation: 1,
            }],
        )
        .await
        .unwrap();
    let k = kernel.clone();
    let h = hub.clone();
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let conn = h.accept().await.unwrap().await.unwrap();
        let session = Session::new(conn, h.id(), Role::Hub).unwrap();
        accepted_tx.send(session.clone()).ok().unwrap();
        session.serve(Arc::new(k)).await
    });
    let conn = device.connect(hub.addr(), ALPN).await.unwrap();
    let session = Session::new(conn, device.id(), Role::Device).unwrap();
    let hub_session = accepted_rx.await.unwrap();
    let reply = session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":1000,"correlation_id":"11".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}})).await.unwrap();
    assert_eq!(reply["type"], "reply", "{reply}");
    let mut event = crate::transcript_export::tests::event();
    // The real closed product catalog refuses health/mail fields at local admission.
    for field in ["health", "mail", "location", "result"] {
        event["payload"].as_object_mut().unwrap().remove(field);
    }
    event["payload"]["heard_reply"] = Value::Null;
    event["payload"]["timing"]["clock_epoch"] = json!("22".repeat(16));
    let source = event["source"].as_str().unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.id().to_string(),"device":device.id().to_string(),"generation":1,"expires":1000,"methods":["hub.events"]});
    let signature = hex::encode(
        key.sign(&signing::preimage("delegation", &statement).unwrap())
            .to_bytes(),
    );
    kernel.register(Registration {coglet:target.clone(),device:device.id().to_string(),grant_generation:1,
        delegation:json!({"statement":statement,"signer":key.public().to_string(),"signature":signature}),
        events:vec![EventGrant {source:source.into(),kind:crate::transcript_export::KIND.into()}],actions:vec![]}).await.unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["version"] = json!("1.0");
    setup["contract_profile"] = json!("surface-0.2");
    setup["manifest"]["subscriptions"] = json!([]);
    let local = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let raw = include_bytes!("../tests/fixtures/transcript.catalog.json");
    let catalog = crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        raw,
        &crate::digest(raw),
        crate::ContractProfile::Surface02,
    )
    .unwrap();
    let mut service =
        RuntimeService::open_with_catalog(&dir.path().join("wal"), &setup, 8, catalog).unwrap();
    let surface = crate::surface::browser_test_session(
        source,
        &local,
        raw,
        &crate::digest(raw),
        &[(crate::transcript_export::KIND, "event")],
    );
    service.state.surface_epochs.insert(source.into(), 1);
    // Disabled admission succeeds without creating any network owner or backlog.
    service.record_surface_event(&surface, &event, 1).unwrap();
    assert!(kernel.events(&target).await.unwrap().is_empty());
    let export = Arc::new(Export {
        pin: TranscriptExportPin {
            source: source.into(),
            local_target: local,
            target: target.clone(),
        },
        session: session.clone(),
        runtime: tokio::runtime::Handle::current(),
        flight: Arc::new(tokio::sync::Semaphore::new(1)),
        active: AtomicBool::new(true),
    });
    *service.transcript_export.lock().unwrap() = Some(export.clone());
    event["seq"] = json!(2);
    service.record_surface_event(&surface, &event, 1).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if !kernel.events(&target).await.unwrap().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let stored = kernel.events(&target).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0], event);
    // Route bytes read from the real Kernel, not the original local event.
    receiver::observe_stored_event(
        dir.path(),
        &hub_key,
        &key,
        device.id(),
        &hub_session,
        &session,
        &target,
        &stored[0],
    )
    .await;
    // Busy means drop, never queue behind the in-flight sender.
    let held = export.flight.acquire().await.unwrap();
    event["seq"] = json!(3);
    service.record_surface_event(&surface, &event, 1).unwrap();
    drop(held);
    assert_eq!(kernel.events(&target).await.unwrap(), stored);
    let mut forged = event.clone();
    forged["source"] = json!(format!("surface:{}", "b".repeat(64)));
    assert!(service.record_surface_event(&surface, &forged, 1).is_err());
    kernel.revoke_peer(device.id()).await.unwrap();
    event["seq"] = json!(4);
    service.record_surface_event(&surface, &event, 1).unwrap();
    // Wait for the actual one-shot owner, not an assumed sleep-based completion.
    let _finished = tokio::time::timeout(Duration::from_secs(2), export.flight.acquire())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kernel.events(&target).await.unwrap(), stored);
    device.close().await;
    hub.close().await;
    server.abort();
}
