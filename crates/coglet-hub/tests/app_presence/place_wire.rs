use super::*;
use coglet_hub::face_presence::{FacePairing, FacePresenceService};
use coglet_proto::conversation::{self, Conversation, Message, OFFER_V8, OFFER_V9, SUPPORTED_V9};
use iroh::{Endpoint, RelayMode};
use std::time::Duration;

#[tokio::test]
async fn v9_gets_one_display_kind_and_v8_keeps_legacy_frames() {
    let root = tempfile::tempdir().unwrap();
    let host = Endpoint::builder(iroh::endpoint::presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(iroh::endpoint::presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    host.set_alpns(vec![conversation::ALPN.to_vec()]);
    let sample = clock::resume(root.path()).unwrap();
    let kernel = Kernel::open_with_presence_clock(
        root.path(),
        host.id(),
        Arc::new(|| Some(1)),
        sample.clone(),
    )
    .unwrap();
    let backend = Arc::new(
        AppPresenceBackend::new(kernel, &format!("coglet:{}", device.id()), sample).unwrap(),
    );
    let (face, _events) = FacePresenceService::start_with_versions(
        backend.clone(),
        device.id(),
        FacePairing {
            hub: host.id().to_string(),
            device: device.id().to_string(),
            addresses: vec![],
        },
        None,
        &SUPPORTED_V9,
    )
    .await
    .unwrap();
    backend.set_handle(face.handle());
    backend
        .connect_domain("computer".into(), host.id(), vec![])
        .await
        .unwrap();
    let serving = host.clone();
    let server = tokio::spawn(async move {
        while let Some(incoming) = serving.accept().await {
            let face = face.clone();
            tokio::spawn(async move {
                face.serve_connection(incoming.await.unwrap()).await;
            });
        }
    });
    let mut app = Conversation::connect_offering(&device, host.addr(), &OFFER_V9)
        .await
        .unwrap();
    assert_eq!(app.version, conversation::VERSION_V9);
    let snapshot = tokio::time::timeout(Duration::from_secs(5), app.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(snapshot, Message::PlacePresence { .. }),
        "{snapshot:?}"
    );
    // Registration/foreground changes also use the unified kind, including replay.
    backend.foreground(1, "test.app".into()).await.unwrap();
    while let Ok(message) = tokio::time::timeout(Duration::from_millis(100), app.next()).await {
        assert!(matches!(message.unwrap(), Message::PlacePresence { .. }));
    }
    backend
        .foreground(2, "com.google.Chrome".into())
        .await
        .unwrap();
    backend
        .set_pages(vec![coglet_hub::app_presence::web::Page {
            site: "https://example.com".into(),
            name: Some("Example".into()),
            visible: true,
            focused: true,
            here: true,
            browser: "chrome".into(),
            platform: "mac".into(),
            ..Default::default()
        }])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match app.next().await.unwrap() {
                Message::PlacePresence { places, .. } => {
                    if let Some(page) = places.iter().find(|p| p.id == "https://example.com") {
                        assert!(page.in_front);
                        assert_eq!(page.attribution, conversation::DeviceAttribution::Inferred);
                        break;
                    }
                }
                message => panic!("unexpected legacy display frame {message:?}"),
            }
        }
    })
    .await
    .unwrap();
    let mut old = Conversation::connect_offering(&device, host.addr(), &OFFER_V8)
        .await
        .unwrap();
    assert_eq!(old.version, conversation::VERSION_V8);
    let snapshot = tokio::time::timeout(Duration::from_secs(5), old.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(snapshot, Message::PresenceUpdate { .. }),
        "{snapshot:?}"
    );
    while let Ok(message) = tokio::time::timeout(Duration::from_millis(100), old.next()).await {
        assert!(!matches!(message.unwrap(), Message::PlacePresence { .. }));
    }
    server.abort();
}
