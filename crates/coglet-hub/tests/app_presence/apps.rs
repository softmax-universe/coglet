use coglet_hub::{
    Kernel,
    app_presence::{AppPresenceBackend, apps, clock},
    face_presence::PresenceBackend,
};
use serde_json::{Value, json};
use std::sync::Arc;
const NOTES: &str = "com.example.Notes";
fn app(runtime: &str, bundle: &str) -> apps::RuntimeApp {
    serde_json::from_value(
        json!({"runtime_id": runtime, "path": format!("/user/a/runtimes/{runtime}"),
        "app_claim": {"app_id": bundle, "display_name": "Notes", "version": "1",
            "device_id": "local", "device_name": "Mac"}}),
    )
    .unwrap()
}
async fn backend(root: &std::path::Path) -> Arc<AppPresenceBackend> {
    let host = iroh::SecretKey::generate().public();
    let sample = clock::resume(root).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root, host, Arc::new(|| Some(1)), sample.clone()).unwrap();
    let face = format!("coglet:{}", iroh::SecretKey::generate().public());
    let backend = Arc::new(AppPresenceBackend::new(kernel, &face, sample).unwrap());
    backend.init_or_upsert_face(host).await.unwrap();
    backend.set_face_present(true, "test").await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    backend
}
fn shown(backend: &AppPresenceBackend) -> Vec<Value> {
    let places = backend.places().into_iter();
    places
        .filter(|p| p.id.starts_with("app:runtime:"))
        .map(|p| {
            assert!(p.valid() && p.in_front && p.coglets.is_empty());
            json!([p.id, p.name])
        })
        .collect()
}
#[tokio::test]
async fn an_app_is_shown_only_while_it_answers_and_is_in_front() {
    let root = tempfile::tempdir().unwrap();
    let backend = backend(root.path()).await;
    backend.foreground(0, NOTES.into()).await.unwrap();
    backend
        .set_runtime_apps(vec![app("w1", NOTES)])
        .await
        .unwrap();
    assert!(shown(&backend).is_empty(), "it has not answered yet");
    assert!(backend.runtime_app_at(None).is_none());
    backend.runtime_app_ready(&app("w1", NOTES)).await.unwrap();
    assert!(
        backend.runtime_app_at(Some(0)).is_none(),
        "not ready at capture"
    );
    backend.foreground(1, NOTES.into()).await.unwrap();
    assert_eq!(
        shown(&backend),
        [json!([format!("app:runtime:{NOTES}"), "Notes"])]
    );
    assert_eq!(backend.runtime_app_at(Some(1)).unwrap().runtime_id, "w1");
    backend
        .foreground(2, "com.apple.finder".into())
        .await
        .unwrap();
    assert!(shown(&backend).is_empty());
    assert!(backend.runtime_app_at(Some(2)).is_none());
    assert!(backend.runtime_app_at(None).is_none());
    assert!(backend.runtime_app_at(Some(1)).is_some(), "as it was asked");
    backend.foreground(3, NOTES.into()).await.unwrap();
    let two = vec![app("w1", NOTES), app("w2", NOTES)];
    backend.set_runtime_apps(two).await.unwrap();
    assert!(shown(&backend).is_empty(), "two windows are ambiguous");
    assert!(backend.runtime_app_at(None).is_none());
    backend.set_runtime_apps(vec![]).await.unwrap();
    backend
        .set_runtime_apps(vec![app("w1", NOTES)])
        .await
        .unwrap();
    assert!(shown(&backend).is_empty(), "gone, so it is asked again");
    assert!(backend.runtime_app_at(Some(1)).is_none());
}
#[tokio::test]
async fn a_foreground_sequence_never_acquires_a_replacement_runtime() {
    let root = tempfile::tempdir().unwrap();
    let backend = backend(root.path()).await;
    backend
        .set_runtime_apps(vec![app("w1", NOTES)])
        .await
        .unwrap();
    backend.runtime_app_ready(&app("w1", NOTES)).await.unwrap();
    backend.foreground(1, NOTES.into()).await.unwrap();
    assert_eq!(backend.runtime_app_at(Some(1)).unwrap().runtime_id, "w1");
    backend.runtime_app_silent(&app("w1", NOTES)).await.unwrap();
    assert!(backend.runtime_app_at(Some(1)).is_none());
    backend.foreground(2, NOTES.into()).await.unwrap();
    backend.runtime_app_ready(&app("w1", NOTES)).await.unwrap();
    assert!(
        backend.runtime_app_at(Some(2)).is_none(),
        "unconfirmed when captured"
    );
    backend
        .set_runtime_apps(vec![app("w2", NOTES)])
        .await
        .unwrap();
    backend.runtime_app_ready(&app("w2", NOTES)).await.unwrap();
    assert_eq!(backend.runtime_app_at(None).unwrap().runtime_id, "w2");
    assert!(
        backend.runtime_app_at(Some(1)).is_none(),
        "w1 cannot turn into w2"
    );
    assert!(backend.runtime_app_at(Some(2)).is_none());
    backend.foreground(3, NOTES.into()).await.unwrap();
    assert_eq!(backend.runtime_app_at(Some(3)).unwrap().runtime_id, "w2");
    let mut changed = app("w2", NOTES);
    changed.path += "/different";
    backend
        .set_runtime_apps(vec![changed.clone()])
        .await
        .unwrap();
    assert!(
        backend.runtime_app_at(Some(3)).is_none(),
        "the route is pinned too"
    );
    backend.foreground(4, NOTES.into()).await.unwrap();
    assert!(shown(&backend).is_empty(), "new path must be probed");
    assert!(backend.runtime_app_at(Some(4)).is_none());
    backend.runtime_app_ready(&app("w2", NOTES)).await.unwrap();
    backend.foreground(5, NOTES.into()).await.unwrap();
    assert!(shown(&backend).is_empty(), "stale completion is ignored");
    assert!(backend.runtime_app_at(Some(5)).is_none());
    assert!(backend.runtime_app_at(None).is_none());
    backend.runtime_app_ready(&changed).await.unwrap();
    backend.foreground(6, NOTES.into()).await.unwrap();
    assert_eq!(backend.runtime_app_at(Some(6)), Some(changed.clone()));
    assert!(!shown(&backend).is_empty());
    backend.runtime_app_silent(&app("w2", NOTES)).await.unwrap();
    backend
        .set_runtime_apps(vec![changed.clone()])
        .await
        .unwrap();
    assert_eq!(backend.runtime_app_at(Some(6)), Some(changed));
    assert!(backend.runtime_app_at(Some(4)).is_none());
    assert!(backend.runtime_app_at(Some(5)).is_none());
}
#[tokio::test]
async fn page_precedence_is_shared_by_display_routing_and_capture() {
    let root = tempfile::tempdir().unwrap();
    let backend = backend(root.path()).await;
    let browser = app("w1", "com.google.Chrome");
    backend
        .set_runtime_apps(vec![browser.clone()])
        .await
        .unwrap();
    backend.runtime_app_ready(&browser).await.unwrap();
    backend
        .foreground(1, browser.app_claim.app_id.clone())
        .await
        .unwrap();
    assert_eq!(backend.runtime_app_at(None), Some(browser.clone()));
    backend
        .set_pages(vec![
            serde_json::from_value(json!({
                "site":"https://example.com", "visible":true, "focused":true,
                "focused_ms":0, "browser":"chrome", "platform":"mac", "here":true
            }))
            .unwrap(),
        ])
        .await
        .unwrap();
    backend
        .foreground(2, browser.app_claim.app_id.clone())
        .await
        .unwrap();
    assert!(
        backend
            .places()
            .iter()
            .any(|p| p.in_front && p.id == "https://example.com")
    );
    assert!(shown(&backend).is_empty());
    assert!(backend.runtime_app_at(None).is_none());
    assert!(backend.runtime_app_at(Some(2)).is_none());
    assert_eq!(backend.runtime_app_at(Some(1)), Some(browser.clone()));
    backend.set_pages(vec![]).await.unwrap();
    assert_eq!(backend.runtime_app_at(None), Some(browser.clone()));
    assert!(backend.runtime_app_at(Some(2)).is_none());
    backend
        .foreground(3, browser.app_claim.app_id.clone())
        .await
        .unwrap();
    assert_eq!(backend.runtime_app_at(Some(3)), Some(browser));
}
#[test]
fn the_computer_id_is_made_once() {
    let home = tempfile::tempdir().unwrap();
    let id = apps::computer_id(home.path()).unwrap();
    assert_eq!(id.len(), 32);
    assert_eq!(apps::computer_id(home.path()).unwrap(), id);
    let file = home
        .path()
        .join("Library/Application Support/Softmax/computer-id");
    std::fs::write(file, "not an id\n").unwrap();
    assert!(apps::computer_id(home.path()).is_none());
}
