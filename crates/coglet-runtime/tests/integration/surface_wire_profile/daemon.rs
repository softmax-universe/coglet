
struct Host {
    dir: PathBuf,
    child: Option<Child>,
    raw: Vec<u8>,
}
struct Link(UnixStream);
impl Host {
    fn new(label: &str, setup: &Value, raw: Vec<u8>) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "swp-{}-{}",
            std::process::id(),
            &digest(label.as_bytes())[..10]
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("binding.json"),
            serde_json::to_vec(&json!({"surface":S,"permitted_coglets":[C]})).unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("setup.json"), serde_json::to_vec(setup).unwrap()).unwrap();
        std::fs::write(dir.join("catalog.json"), &raw).unwrap();
        Self {
            dir,
            child: None,
            raw,
        }
    }
    fn start(&mut self, profile_flag: bool) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cogletd"));
        c.arg("--surface-service-socket")
            .arg(self.dir.join("sock/control"))
            .arg(self.dir.join("binding.json"))
            .arg(unsafe { libc::geteuid() }.to_string())
            .arg(self.dir.join("state.wal"))
            .arg(self.dir.join("setup.json"))
            .arg("--trusted-extension-catalog")
            .arg(self.dir.join("catalog.json"))
            .arg(digest(&self.raw));
        if profile_flag {
            c.args(["--contract-profile", "surface-0.2"]);
        }
        self.child = Some(c.stdout(Stdio::null()).spawn().unwrap());
    }
    fn connect(&mut self) -> Link {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(s) = UnixStream::connect(self.dir.join("sock/control")) {
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                return Link(s);
            }
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "daemon exited before socket readiness"
            );
            assert!(Instant::now() < deadline, "daemon startup timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            child.wait().unwrap();
        }
        let _ = std::fs::remove_file(self.dir.join("sock/control"));
    }
    /// Copy of the WAL taken while the daemon still owns the exclusive lock.
    fn snapshot(&self) -> Value {
        let copy = self.dir.join("snapshot.wal");
        std::fs::copy(self.dir.join("state.wal"), &copy).unwrap();
        DurableStore::open(&copy).unwrap().state().unwrap().clone()
    }
    fn state(&self) -> Value {
        DurableStore::open(&self.dir.join("state.wal"))
            .unwrap()
            .state()
            .unwrap()
            .clone()
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
impl Link {
    fn send(&mut self, kind: &str, body: Value) {
        let raw = cbor(&json!({"type":kind,"body":body})).unwrap();
        self.0.write_all(&(raw.len() as u32).to_be_bytes()).unwrap();
        self.0.write_all(&raw).unwrap();
    }
    fn frame(&mut self) -> Option<(Vec<u8>, Value)> {
        let mut h = [0; 4];
        match self.0.read_exact(&mut h) {
            Ok(()) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                return None;
            }
            Err(e) => panic!("socket read: {e}"),
        }
        let mut raw = vec![0; u32::from_be_bytes(h) as usize];
        self.0.read_exact(&mut raw).unwrap();
        let m = dec(&raw);
        Some((raw, m))
    }
    fn recv(&mut self, kind: &str) -> (Vec<u8>, Value) {
        loop {
            let (raw, m) = self
                .frame()
                .unwrap_or_else(|| panic!("closed waiting for {kind}"));
            if m["type"] == kind {
                return (raw, m);
            }
            assert_eq!(m["type"], "health", "unexpected {m} waiting for {kind}");
        }
    }
    fn barrier(&mut self) {
        self.send(
            "health",
            json!({"state":"ready","clock":1400,"pending":0,"correlation_id":"d".repeat(32)}),
        );
        loop {
            let (_, m) = self.recv("health");
            if m["body"]["correlation_id"] == "d".repeat(32) {
                return;
            }
        }
    }
    /// EOF/reset or explicit error is refusal; timeout is not.
    fn refused(&mut self) {
        loop {
            match self.frame() {
                None => return,
                Some((_, m)) if m["type"] == "error" => return,
                // Retained built-in dispatches reconcile on hello, before any
                // capability message; that is existing behavior, not authority.
                Some((_, m)) if m["type"] == "health" || m["type"] == "act" => (),
                Some((_, m)) => panic!("unexpected frame during refusal: {m}"),
            }
        }
    }
}

#[test]
#[allow(non_snake_case)]
fn CogletdWireProfileNegotiationAndDowngradeTest() {
    let raw = app_catalog();
    let mut h = Host::new("wire", &app_setup(), raw.clone());
    let setup_text = serde_json::to_vec(&app_setup()).unwrap();
    assert!(!setup_text.is_empty());
    h.start(false); // setup.contract_profile selects the ceiling; flag omitted
    // Daemon without matching flag must not have started: setup says 0.2, flag absent.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if h.child.as_mut().unwrap().try_wait().unwrap().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "selector conflict did not fail startup"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    h.child = None;
    // Matching trusted selectors: use the setup without its own field plus the flag.
    let mut plain = app_setup();
    plain.as_object_mut().unwrap().remove("contract_profile");
    std::fs::write(
        h.dir.join("setup.json"),
        serde_json::to_vec(&plain).unwrap(),
    )
    .unwrap();
    h.start(true);
    let hello = |versions: Value| json!({"surface":S,"offer":{"versions":versions},"clock":1000,"correlation_id":"1".repeat(32)});
    let caps = |entries: Value| caps_for(entries);
    let mut l = h.connect();
    l.send("hello", hello(json!(["0.1", "0.2"])));
    assert_eq!(
        l.recv("hello_reply").1["body"]["selection"]["version"],
        "0.2"
    );
    l.send(
        "capabilities",
        caps(json!([face_entry(), speech_entry(), app_entry()])),
    );
    l.send("grants", all_app_grants(1));
    // Native socket delivers the app read and actions (new names on 0.2 only).
    let read = l.recv("read");
    assert_eq!(read.1["body"]["capability"], "softmax.app.state");
    assert!(!frozen_valid(&read.0));
    let (face_raw, face) = l.recv("act");
    assert_eq!(face["body"]["action"]["id"], FACE);
    let (app_raw, app) = l.recv("act");
    assert_eq!(app["body"]["action"]["capability"], "softmax.app.navigate");
    assert!(!frozen_valid(&app_raw));
    l.send(
        "read_reply",
        json!({"correlation_id":READ,"ok":true,"value":{"revision":2},"snapshot":1200}),
    );
    l.send("event", view_event(1, None));
    l.send("event", speech_event(2));
    l.barrier();
    let before = h.snapshot();
    // Invalid field on the same link: socket closes.
    l.send("event", view_event(3, Some(("extra", json!(1)))));
    l.refused();
    h.stop();
    drop(l);
    assert_eq!(before["contract_profile"], "surface-0.2");
    assert_eq!(before["catalog_pin"], digest(&raw));
    assert_eq!(before["private_events"].as_object().unwrap().len(), 2);
    assert!(before["dispatches"][APP]["envelope_hex"].is_string());
    assert_eq!(
        before["supervisor_reads"][READ]["response"]["value"],
        json!({"revision":2})
    );

    // Restart: peer offers only 0.1. Face/speech work; product names and retry fenced.
    h.start(true);
    let mut l = h.connect();
    l.send("hello", hello(json!(["0.1"])));
    assert_eq!(
        l.recv("hello_reply").1["body"]["selection"]["version"],
        "0.1"
    );
    l.send("capabilities", caps(json!([face_entry(), speech_entry()])));
    l.send("grants", grants(2, FACE_SPEECH, FACE_SPEECH_RES));
    let retry = l.recv("act");
    assert_eq!(retry.0, face_raw, "Face retry exact retained bytes");
    assert_eq!(retry.1["body"]["action"]["id"], FACE);
    l.send("event", speech_event(3));
    l.barrier(); // any app act/read would arrive before the barrier reply
    l.send("event", view_event(4, None));
    l.refused();
    for bad in [
        caps(
            json!([face_entry(), {"name":"softmax.app","events":[],"reads":[],"actions":[],"exclusive":[],"schemas":{}}]),
        ),
        caps(json!([app_entry()])),
    ] {
        let mut l = h.connect();
        l.send("hello", hello(json!(["0.1"])));
        l.recv("hello_reply");
        l.send("capabilities", bad);
        l.refused();
    }
    h.stop();
    let after = h.state();
    assert_eq!(after["contract_profile"], "surface-0.2");
    assert_eq!(after["catalog_pin"], digest(&raw));
    assert_eq!(after["dispatches"][APP], before["dispatches"][APP]);
    assert_eq!(
        after["dispatches"][FACE]["envelope_hex"],
        before["dispatches"][FACE]["envelope_hex"]
    );
    assert!(
        after["private_events"]
            .as_object()
            .unwrap()
            .values()
            .all(|e| e["event"]["kind"] != "softmax.app.view_changed")
    );

    // Same app retry is reconciled byte-for-byte on a fresh 0.2 link.
    h.start(true);
    let mut l = h.connect();
    l.send("hello", hello(json!(["0.2"])));
    l.recv("hello_reply");
    l.send(
        "capabilities",
        caps(json!([face_entry(), speech_entry(), app_entry()])),
    );
    l.send("grants", all_app_grants(3));
    let mut seen = Vec::new();
    while seen.len() < 2 {
        seen.push(l.recv("act").0);
    }
    assert!(seen.contains(&app_bytes_from(&before)));
}
fn app_bytes_from(state: &Value) -> Vec<u8> {
    hex::decode(state["dispatches"][APP]["envelope_hex"].as_str().unwrap()).unwrap()
}
