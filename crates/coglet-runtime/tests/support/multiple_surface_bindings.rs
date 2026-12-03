//! Actual daemon multi-listener custody tests. Not WorkRouter or native guest proof.
use super::*;
const ROUTER: &str = "surface:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

fn binding_args(h: &Host, surface: &str, owner: &str) -> Vec<String> {
    let file = h.dir.join("router.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&json!({"surface":surface,"permitted_coglets":[owner]})).unwrap(),
    )
    .unwrap();
    vec![
        "--additional-surface-binding".into(),
        h.dir.join("sock/router").to_str().unwrap().into(),
        file.to_str().unwrap().into(),
        unsafe { libc::geteuid() }.to_string(),
    ]
}
fn router(h: &Host) -> Link {
    let stream = UnixStream::connect(h.dir.join("sock/router")).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    Link(stream)
}
fn ready_as(link: &mut Link, surface: &str, owner: &str) {
    let mut hi = hello();
    hi["surface"] = json!(surface);
    link.send("hello", hi);
    link.recv("hello_reply");
    link.send("capabilities", capabilities(&artifact()));
    link.send("grants", grants(&all_ops(), owner));
    assert_eq!(link.barrier()["body"]["state"], "ready");
}

#[test]
fn daemon_distinct_surface_bindings_preserve_source_and_owner_custody() {
    let mut h = Host::new("multi-binding-isolation", false, RAW, &[C]);
    let extra = binding_args(&h, ROUTER, OTHER);
    h.child = Some(
        h.command()
            .args(h.pin_args(&digest(RAW)))
            .args(extra)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut speech = h.connect();
    ready_as(&mut speech, S, C);
    let mut peer = router(&h);
    ready_as(&mut peer, ROUTER, OTHER);
    // Both sessions stay alive concurrently. A router cannot borrow speech's
    // envelope source even when the payload and operation are otherwise valid.
    peer.send(
        "event",
        observation("game.state", json!({}), json!({"paused":false})),
    );
    peer.refused();
    assert_eq!(speech.barrier()["body"]["state"], "ready");
    drop(peer);
    let mut peer = router(&h);
    let mut hi = hello();
    hi["surface"] = json!(ROUTER);
    peer.send("hello", hi);
    peer.recv("hello_reply");
    peer.send("capabilities", capabilities(&artifact()));
    // The supervisor permitted OTHER only. C's grants must not be accepted.
    peer.send("grants", grants(&all_ops(), C));
    peer.refused();
    assert_eq!(speech.barrier()["body"]["state"], "ready");
    h.stop();
    drop(peer);
    drop(speech);
    let state = h.state();
    assert_eq!(state["surface_epochs"][S], 1);
    assert_eq!(state["surface_epochs"][ROUTER], 1);
    assert!(state["private_events"].as_object().unwrap().is_empty());
}

#[test]
fn daemon_rejects_duplicate_or_unbounded_binding_before_listening() {
    let h = Host::new("multi-binding-invalid", false, RAW, &[C]);
    h.startup_fails(&binding_args(&h, S, OTHER));
    let mut args = binding_args(&h, ROUTER, OTHER);
    args[1] = h.dir.join("sock/control").to_str().unwrap().into();
    h.startup_fails(&args);
    let mut args = binding_args(&h, ROUTER, OTHER);
    args[3] = "not-a-uid".into();
    h.startup_fails(&args);
    let repeated: Vec<_> = (0..8)
        .flat_map(|_| binding_args(&h, ROUTER, OTHER))
        .collect();
    h.startup_fails(&repeated);
    assert!(
        !h.dir.join("state.wal").exists(),
        "invalid bindings opened durable custody"
    );
    assert!(!h.dir.join("sock/router").exists());
}
