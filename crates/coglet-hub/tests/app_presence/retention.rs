use coglet_hub::{
    Kernel,
    app_presence::{AppPresenceBackend, MatchRule, clock},
    face_presence::{FacePairing, FacePresenceService, PresenceBackend},
};
use iroh::SecretKey;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn detached_handle_preserves_checkins_and_cross_domain_arrival_order() {
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let backend = Arc::new(
        AppPresenceBackend::new(
            kernel.clone(),
            &format!("coglet:{}", SecretKey::generate().public()),
            sample,
        )
        .unwrap(),
    );
    let (service, _inbound) = FacePresenceService::start(
        backend.clone(),
        host,
        FacePairing {
            hub: format!("hub:{host}"),
            device: host.to_string(),
            addresses: vec![],
        },
        None,
    )
    .await
    .unwrap();
    backend.set_handle(service.handle());
    for domain in ["older", "minecraft"] {
        backend
            .connect_domain(
                domain.into(),
                host,
                vec![MatchRule {
                    app_bundle_id: format!("net.{domain}"),
                }],
            )
            .await
            .unwrap();
    }
    // Runtime has a handle even before any Face attaches. Capacity rollover
    // must not consume the durable check-in in that state.
    for seq in 1..=64 {
        backend.proactive("minecraft", json!({"kind":"minecraft.update","seq":seq,"logical_time":seq,"payload":{"text":format!("detached {seq}")},"correlation_id":"a".repeat(32)})).await.unwrap();
    }
    backend.tick().await.unwrap();
    assert!(
        kernel
            .presence_pending_outbox()
            .await
            .unwrap()
            .iter()
            .any(|e| e.request["params"]["held"]
                .as_array()
                .is_some_and(|h| !h.is_empty()))
    );
    backend.set_face_present(true, "attach").await.unwrap();
    assert!(kernel.presence_pending_outbox().await.unwrap().is_empty());
    assert_eq!(
        backend
            .recent_and_held_domain_updates()
            .await
            .unwrap()
            .last()
            .unwrap()
            .1,
        "detached 64"
    );
    // Eight older holds cannot evict a newer update just because the newer
    // domain re-enters first. Nor can draining the older domain reverse it.
    for seq in 1..=8 {
        backend.proactive("older", json!({"kind":"older.update","seq":seq,"logical_time":seq,"payload":{"text":format!("older {seq}")},"correlation_id":"b".repeat(32)})).await.unwrap();
    }
    backend.proactive("minecraft", json!({"kind":"minecraft.update","seq":65,"logical_time":65,"payload":{"text":"newest Minecraft report"},"correlation_id":"c".repeat(32)})).await.unwrap();
    backend.foreground(1, "net.minecraft".into()).await.unwrap();
    let updates = backend.recent_and_held_domain_updates().await.unwrap();
    assert_eq!(updates.len(), 8);
    assert_eq!(updates.last().unwrap().1, "newest Minecraft report");
    backend.foreground(2, "net.older".into()).await.unwrap();
    let updates = backend.recent_and_held_domain_updates().await.unwrap();
    assert_eq!(updates.len(), 8);
    assert_eq!(updates.last().unwrap().1, "newest Minecraft report");
    // Unconsumed bubble updates survive detach/reconnect until explicitly drained.
    backend.set_face_present(false, "detach").await.unwrap();
    assert_eq!(
        backend
            .recent_and_held_domain_updates()
            .await
            .unwrap()
            .last()
            .unwrap()
            .1,
        "newest Minecraft report"
    );
    backend.set_face_present(true, "reattach").await.unwrap();
    let _ = backend.consume_domain_updates("older").await.unwrap();
    let _ = backend.consume_domain_updates("minecraft").await.unwrap();
    assert_eq!(
        backend
            .recent_and_held_domain_updates()
            .await
            .unwrap()
            .last()
            .unwrap()
            .1,
        "newest Minecraft report"
    );
    backend.set_face_present(false, "detach").await.unwrap();
    assert!(
        backend
            .recent_and_held_domain_updates()
            .await
            .unwrap()
            .is_empty()
    );
}
