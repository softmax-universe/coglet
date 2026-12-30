use super::{super::accounts::tests::signed_in, *};
use iroh::SecretKey;

async fn say(stream: &mut UnixStream, value: Value) -> Value {
    socket::write(stream, &value).await.unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(5), socket::read(stream));
    answer.await.unwrap().unwrap()
}

/// Being signed in is not enough: the switch on the Mac decides, at each read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_is_read_only_while_the_app_offers_it() {
    let root = tempfile::tempdir().unwrap();
    let device = SecretKey::generate().public();
    let clock = super::super::clock::resume(root.path()).unwrap();
    let kernel = crate::Kernel::open_with_presence_clock(
        root.path(),
        device,
        Arc::new(|| Some(1)),
        clock.clone(),
    )
    .unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = AppPresenceBackend::new(kernel, &face, clock).unwrap();
    let (accounts, asked) = signed_in(json!({"status":200,"data":[]}));
    let mut bridge = Bridge::new(Arc::new(backend), Arc::new(accounts));
    // A credential broker that hangs. Its timeout makes a blocking catalog fail, not hang.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    Arc::get_mut(&mut bridge).unwrap().media =
        super::super::media::Media::new(Arc::new(move |_| {
            let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(30));
            Err("no credential".into())
        }));
    let tool = "github.notifications";
    let read = |in_time| {
        let bridge = bridge.clone();
        let read = move || bridge.read_account(tool, &json!({}), in_time);
        async move { tokio::task::spawn_blocking(read).await.unwrap() }
    };
    let offer = |tools: &[&str]| {
        let catalog = tools.iter().map(|name| json!({"name": name})).collect();
        let peer = Peer {
            pid: None,
            generation: 1,
            sender: mpsc::channel(1).0,
            catalog,
            pending: Mutex::default(),
        };
        let mut peers = bridge.peers.lock().unwrap();
        peers.insert("computer".into(), Arc::new(peer));
    };

    assert_eq!(read(true).await["error"], "switched_off");
    assert_eq!(
        bridge.make_image("media.generate_image", &json!({"prompt":"x"}), || true)["error"],
        "switched_off"
    );
    offer(&["media.generate_image"]);
    assert_eq!(
        bridge.make_image("media.generate_image", &json!({"prompt":"x"}), || false)["error"],
        "cancelled"
    );
    // Ordinary conversation handling reads the catalog while the broker still hangs.
    offer(&["display.list", "media.generate_image"]);
    let asked = std::time::Instant::now();
    for _ in 0..100 {
        assert_eq!(
            bridge.catalog().unwrap(),
            [json!({"name": "display.list"})]
        );
        assert!(!bridge.offers_browser());
    }
    assert!(asked.elapsed() < Duration::from_secs(5));
    drop(release);
    offer(&[]);
    // Settings can ask about the account. That offers nothing.
    let (mut settings, hub) = UnixStream::pair().unwrap();
    let asking = bridge.clone();
    tokio::spawn(async move { asking.connection(hub).await });
    let question = json!({"kind":"account","service":"github","do":"status"});
    assert_eq!(say(&mut settings, question).await["state"], "connected");
    assert_eq!(read(true).await["error"], "switched_off");
    offer(&["display.list", "slack.search"]);
    assert_eq!(read(true).await["error"], "switched_off");
    assert!(!asked.try_iter().any(|(path, _)| path.contains("/tools/")));

    offer(&["display.list", tool]);
    assert_eq!(read(false).await["error"], "deadline_exceeded");
    assert_eq!(read(true).await["unread"], json!([]));
    offer(&["display.list"]);
    assert_eq!(read(true).await["error"], "switched_off");
}
