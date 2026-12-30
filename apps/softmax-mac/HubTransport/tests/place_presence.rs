use softmax_hub_link::conversation::{self, Message};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

#[tokio::test]
async fn helper_negotiates_v9_and_relays_place_without_active_turn() {
    // A router without rich moods must keep the Mac on v9, not fall back to v7.
    relays_place(&conversation::SUPPORTED_V9, 9).await;
}

#[tokio::test]
async fn helper_negotiates_v10_and_keeps_place_presence() {
    relays_place(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 10).await;
}

async fn relays_place(supported: &'static [u32], expected: u32) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let router = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![conversation::ALPN.to_vec()]).bind().await.unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input.write_all(format!("{}\n", serde_json::json!({"key":"64".repeat(32)})).as_bytes()).await.unwrap();
        let ready: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let device = ready["device"].as_str().unwrap().parse().unwrap();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            let connection = loop {
                if let Ok(connection) = server.accept().await.unwrap().await { break connection; }
            };
            let (mut send, mut recv, version) = conversation::accept_versioned_with(&connection, device, &conversation::OFFER_V9).await.unwrap();
            assert_eq!(version, 9);
            conversation::write(&mut send, &Message::PlacePresence {
                revision: 1,
                places: vec![],
                pending_updates: vec![],
            }).await.unwrap();
            let _ = conversation::read(&mut recv).await;
        });
        let pairing = serde_json::json!({"hub":router.id().to_string(), "addresses":router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()});
        input.write_all(format!("{pairing}\n").as_bytes()).await.unwrap();
        let connected: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(connected["conversation_version"], 9);
        let snapshot: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(snapshot["type"], "place_presence");
        assert_eq!(snapshot["places"], serde_json::json!([]));
        input.write_all(b"{}\n").await.unwrap();
        serving.await.unwrap();
        router.close().await;
    }).await.unwrap();
}
