use super::*;
use coglet_hub::app_presence::{PlaceDescription, web::Page};
use coglet_proto::conversation::DeviceAttribution;

#[tokio::test]
async fn one_record_for_app_game_page_and_legacy_registration() {
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let backend = AppPresenceBackend::new(kernel, &format!("coglet:{host}"), sample).unwrap();
    backend.init_or_upsert_face(host).await.unwrap();
    backend.set_face_present(true, "test").await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    for (domain, bundle, name) in [
        ("drawing", "test.drawing", "Drawing Studio"),
        ("racing", "test.racing", "Race Track"),
    ] {
        backend
            .connect_place(
                domain.into(),
                host,
                vec![MatchRule {
                    app_bundle_id: bundle.into(),
                }],
                Some(PlaceDescription {
                    name: name.into(),
                    icon: None,
                }),
                false,
            )
            .await
            .unwrap();
    }
    for (seq, bundle, name) in [
        (1, "test.drawing", "Drawing Studio"),
        (2, "test.racing", "Race Track"),
    ] {
        backend.foreground(seq, bundle.into()).await.unwrap();
        let places = backend.places();
        assert!(places.iter().all(|p| p.valid()));
        let front: Vec<_> = places.iter().filter(|p| p.in_front).collect();
        assert_eq!(front.len(), 1);
        assert_eq!(front[0].name, name);
        assert_eq!(front[0].device, Some(host.to_string()));
        assert_eq!(front[0].attribution, DeviceAttribution::Reported);
        assert_eq!(front[0].coglets.len(), 1);
    }
    backend
        .foreground(3, "com.google.Chrome".into())
        .await
        .unwrap();
    backend
        .set_pages(vec![Page {
            site: "https://example.com".into(),
            name: Some("Example".into()),
            visible: true,
            focused: true,
            focused_ms: 0,
            browser: "chrome".into(),
            platform: "mac".into(),
            here: true,
            ..Default::default()
        }])
        .await
        .unwrap();
    let places = backend.places();
    let page = places
        .iter()
        .find(|p| p.id == "https://example.com")
        .unwrap();
    assert!(page.in_front);
    assert_eq!(page.attribution, DeviceAttribution::Inferred);
    assert!(
        page.coglets.is_empty(),
        "inference must not invent membership"
    );
    assert_eq!(places.iter().filter(|p| p.in_front).count(), 1);
    assert_eq!(
        backend.focus().active_app,
        "computer",
        "display must not change routing"
    );
    backend
        .set_face_present(false, "test detach")
        .await
        .unwrap();
    assert!(
        backend
            .places()
            .iter()
            .all(|p| !p.in_front && !p.id.starts_with("https:"))
    );
    assert!(backend.places().iter().any(|p| p.name == "Computer"));
}
