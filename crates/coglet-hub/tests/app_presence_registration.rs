//! Computer-domain catalog registration limits track `CAPABILITIES`, not a literal.
use coglet_hub::{
    Kernel,
    app_presence::{Settings, clock, runtime::Runtime, socket},
    operator::socket::StateLock,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{net::UnixStream, time::timeout};

fn entry(name: &str) -> Value {
    json!({"name":name,"parameters":{"type":"object","properties":{}}})
}

async fn register(root: &std::path::Path, hub: &str, catalog: Vec<Value>) -> Value {
    let mut stream = UnixStream::connect(root.join("domains.sock"))
        .await
        .unwrap();
    socket::write(
        &mut stream,
        &json!({"kind":"register","domain":"computer","device":hub,"match_rules":[],"catalog":catalog}),
    )
    .await
    .unwrap();
    // A rejected registration closes the stream without an acknowledgement.
    match timeout(Duration::from_secs(5), socket::read(&mut stream))
        .await
        .unwrap()
    {
        Ok(frame) => frame,
        Err(_) => json!({"kind":"rejected"}),
    }
}

#[tokio::test]
async fn bridge_accepts_every_capability_and_rejects_unknown_or_excess() {
    let root = tempfile::Builder::new()
        .prefix("reg-")
        .tempdir_in(".")
        .unwrap();
    let root_path = std::path::Path::new(root.path().file_name().unwrap());
    std::fs::set_permissions(root_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = StateLock::acquire(root_path).unwrap();
    let hub = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let device = SecretKey::generate().public();
    let sample = clock::resume(root_path).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root_path, hub.id(), Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let runtime = Runtime::start(
        root_path,
        &lock,
        kernel,
        &hub,
        Settings {
            paired_device: device.to_string(),
            face_coglet: format!("coglet:{}", SecretKey::generate().public()),
            openai_scope: "openai.inference".into(),
            model: "gpt-5.4".into(),
            cleaner_model: "off".into(),
            language: None,
            tts_endpoint: coglet_hub::app_presence::DEFAULT_TTS_ENDPOINT.into(),
            llm_endpoint: coglet_hub::app_presence::DEFAULT_LLM_ENDPOINT.into(),
        },
        sample,
        None,
    )
    .await
    .unwrap();
    let hub_id = hub.id().to_string();

    // Unknown capability: refused.
    let frame = register(root_path, &hub_id, vec![entry("display.explode")]).await;
    assert_eq!(frame["kind"], "rejected");
    // Duplicate capability: refused.
    let frame = register(
        root_path,
        &hub_id,
        vec![entry("display.show"), entry("display.show")],
    )
    .await;
    assert_eq!(frame["kind"], "rejected");
    // More entries than there are operations: refused.
    let mut excess: Vec<Value> = coglet_llm::computer::CAPABILITIES
        .iter()
        .map(|c| entry(c))
        .collect();
    excess.push(entry("browser.press"));
    excess.push(entry("display.show"));
    let frame = register(root_path, &hub_id, excess).await;
    assert_eq!(frame["kind"], "rejected");
    // The full catalog is accepted, with the press that only the coglets use.
    let mut full: Vec<Value> = coglet_llm::computer::CAPABILITIES
        .iter()
        .map(|c| entry(c))
        .collect();
    full.push(entry("browser.press"));
    let frame = register(root_path, &hub_id, full).await;
    assert_eq!(frame, json!({"kind":"registered","domain":"computer"}));

    runtime.shutdown().await;
}
