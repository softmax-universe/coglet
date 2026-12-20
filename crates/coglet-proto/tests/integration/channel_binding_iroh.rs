#[path = "../support/channel_binding.rs"]
mod support;
use support::Pair;
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exporter_binds_real_enrolled_connection_and_refuses_closed_or_unenrolled() {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let p = Pair::new(0x21, false).await;
        assert!(p.device.channel_binding().is_err());
        assert!(p.hub.channel_binding().is_err());
        drop(p);
        let p = Pair::new(0x31, true).await;
        let binding = p.device.channel_binding().unwrap();
        assert_eq!(binding, p.hub.channel_binding().unwrap());
        assert_eq!(binding, p.device.clone().channel_binding().unwrap());
        // New endpoints, same synthetic identities, fresh encrypted connection.
        let other = Pair::new(0x31, true).await;
        assert_eq!(p.server.id(), other.server.id());
        assert_eq!(p.client.id(), other.client.id());
        assert_ne!(binding, other.device.channel_binding().unwrap());
        p.connection.close(0u32.into(), b"fixture close");
        assert!(p.device.channel_binding().is_err());
        for _ in 0..100 {
            if p.hub.channel_binding().is_err() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("peer close not observed");
    })
    .await
    .unwrap();
}
