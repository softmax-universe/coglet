//! Actual signed DeviceHandler + original TLS peer startup/fence control.
//! Browser UDS/TLS server are fixtures; this is not native enrollment or L4.
use super::*;
use coglet_hub::browser_supervisor::{BrowserInstalledSupervisor, StopReason};
use coglet_hub::operator::socket::StateLock;

#[path = "browser_supervisor_driver.rs"]
mod driver;

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    env: &Env,
    handler: &DeviceHandler,
    owner: &str,
    binding: &BrowserBinding,
    browser: coglet_runtime::socket::BrowserWorkAdapterSession,
    browser_peer: &mut std::os::unix::net::UnixStream,
    provider: (
        coglet_runtime::NativeBrowserProviderConnection,
        provider_peer::Peer,
    ),
    publish_terminal: Option<bool>,
    child_control: bool,
    deny_execution: bool,
    remote: Option<&RemoteHub>,
) {
    let lock = StateLock::acquire(&env.root).unwrap();
    let path = env.root.join("authority.sqlite");
    let origin = handler.share_service(owner).unwrap();
    let speech = handler
        .attach_browser_original_speech(owner, binding)
        .await
        .unwrap();
    assert!(
        handler
            .attach_browser_original_speech(owner, binding)
            .await
            .is_err(),
        "reserved original source is once-only"
    );
    let (connection, provider_peer) = provider;
    let household = "1".repeat(32);
    let opening = async {
        let mut origin = witness(env, owner);
        let mut executor = witness(env, &binding.browser_executor);
        if let Some(remote) = remote {
            origin.grant.method = "hub.inbox".into();
            executor.grant.method = "hub.inbox".into();
            BrowserInstalledSupervisor::open_remote(
                remote.session.clone(),
                handler,
                binding,
                browser,
                origin,
                executor,
                connection,
                speech,
                Duration::from_secs(30),
            )
            .await
        } else {
            BrowserInstalledSupervisor::open(
                Store::open(&path).unwrap(),
                &lock,
                handler,
                &household,
                binding,
                browser,
                origin,
                executor,
                connection,
                speech,
                Duration::from_secs(30),
            )
            .await
        }
    };
    tokio::pin!(opening);
    let mut supervisor = loop {
        tokio::select! {
            result = &mut opening => break result.expect("signed installed supervisor startup"),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                let now = origin.lock().unwrap().supervised_clock_mapping().unwrap().0;
                let bytes = coglet_runtime::cbor(&json!({"type":"health","body":{
                    "state":"ready","clock":now,"pending":0,"correlation_id":"f".repeat(32)}})).unwrap();
                browser_peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
                browser_peer.write_all(&bytes).unwrap();
            }
        }
    };
    assert!(StateLock::acquire(&env.root).is_err());
    if child_control {
        let child = supervisor.handoff_child().unwrap();
        assert!(supervisor.handoff().is_err(), "no mixed C/child handoff");
        assert!(supervisor.handoff_child().is_err(), "no second child owner");
        let (parent, socket) = std::os::unix::net::UnixStream::pair().unwrap();
        parent
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        parent
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let worker = std::thread::spawn(move || child.serve(socket));
        let parent = Mutex::new(parent);
        driver::run(
            env,
            handler,
            owner,
            &origin,
            browser_peer,
            &mut supervisor,
            &parent,
            provider_peer,
            publish_terminal.unwrap(),
            deny_execution,
            None,
        )
        .await;
        // The driver already retired the actual supervisor. The sole control
        // server must notice retirement even while idle with a live parent fd.
        assert!(worker.join().unwrap().is_err());
        return;
    }
    let handle = supervisor.handoff().unwrap();
    assert!(
        supervisor.handoff().is_err(),
        "one original SDK handoff only"
    );
    let mut reply = vec![0; 16384];
    let mut written = 0;
    let request = br#"{"op":"terminal"}"#;
    // SAFETY: exact live native handle, nonoverlapping bounded buffers, serialized
    // borrower, exactly one release after the supervisor has fenced.
    assert_eq!(
        unsafe {
            (handle.request)(
                handle.context,
                request.as_ptr(),
                request.len(),
                reply.as_mut_ptr(),
                reply.len(),
                &mut written,
            )
        },
        0
    );
    assert_eq!(
        &reply[..written],
        b"null",
        "startup cannot synthesize a completed call"
    );
    if let Some(deny_disclosure) = publish_terminal {
        driver::run(
            env,
            handler,
            owner,
            &origin,
            browser_peer,
            &mut supervisor,
            &handle,
            provider_peer,
            deny_disclosure,
            deny_execution,
            remote,
        )
        .await;
        unsafe { (handle.release)(handle.context) };
        return;
    }
    assert!(
        !supervisor.poll().unwrap(),
        "idle installed guests do not invent work"
    );
    // Lose real managed currentness before preflight. A capacity-query failure
    // must fence provider/SDK and retire durably, not return with an open owner.
    {
        let mut s = origin.lock().unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        s.managed_stop(now).unwrap();
    }
    assert!(supervisor.poll().is_err());
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT state FROM browser_supervisor", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "retired",
        "failing poll itself must retire BEFORE explicit lifecycle cleanup or Drop"
    );
    assert!(supervisor.publish_original_terminal("unused").is_err());
    assert!(supervisor.poll().is_err(), "retirement is irreversible");
    assert_eq!(
        unsafe {
            (handle.request)(
                handle.context,
                request.as_ptr(),
                request.len(),
                reply.as_mut_ptr(),
                reply.len(),
                &mut written,
            )
        },
        -1
    );
    supervisor.retire(StopReason::CaptureChange).unwrap();
    drop(supervisor);
    assert_eq!(
        unsafe {
            (handle.request)(
                handle.context,
                request.as_ptr(),
                request.len(),
                reply.as_mut_ptr(),
                reply.len(),
                &mut written,
            )
        },
        -1,
        "retained SDK borrower cannot outlive host publication authority"
    );
    unsafe { (handle.release)(handle.context) };
    provider_peer.start.send(false).unwrap();
    assert!(
        provider_peer.done.join().unwrap().is_empty(),
        "no provider terminal or flush after fence"
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT state FROM browser_supervisor", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "retired"
    );
}
