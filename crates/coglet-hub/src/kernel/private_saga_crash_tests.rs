//! SIGKILL the process owning the real joined libraries and authenticated
//! Sessions, then reopen the SAME SQLite/WAL bytes in a fresh process. This is
//! not a production cogletd/operator binding, native guest or ADR aggregate.
use super::*;
use coglet_proto::private_ownership::Commit;
use std::{
    fs,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Instant,
};

const SELECTOR: &str = "kernel::private_ownership_tests::wire_saga::crash::ownership_joined_sigkill_incomplete_phases_authenticated_restart";
const CONTROL: &str = "COGLET_PRIVATE_CRASH_CONTROL";
const PHASES: &[&str] = &[
    "router_prepared",
    "old_fenced_held_publication",
    "old_acknowledged",
    "both_acknowledged",
    "router_committed",
    "old_certificate_applied",
    "new_owner_fresh_history",
];

// Killing/reaping is mandatory on every parent assertion/unwind path.
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn spawn(root: &Path, phase: usize, mode: &str) -> Process {
    let log = fs::File::create(root.join(format!("{mode}.log"))).unwrap();
    Process(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", SELECTOR, "--nocapture", "--test-threads=1"])
            .env(CONTROL, root)
            .env("COGLET_PRIVATE_CRASH_PHASE", phase.to_string())
            .env("COGLET_PRIVATE_CRASH_MODE", mode)
            // All child fixture roots are inside the parent's RAII directory,
            // including those whose destructors SIGKILL necessarily skips.
            .env("TMPDIR", root)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    )
}
fn logs(root: &Path, mode: &str) -> String {
    fs::read_to_string(root.join(format!("{mode}.log"))).unwrap_or_default()
}
fn wait_ready(child: &mut Process, root: &Path) {
    let end = Instant::now() + Duration::from_secs(60);
    while !root.join("ready.json").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "crash child exited before durable phase witness: {}",
            logs(root, "crash")
        );
        assert!(
            Instant::now() < end,
            "crash readiness deadline: {}",
            logs(root, "crash")
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn wait_success(child: &mut Process, root: &Path) {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "fresh-process recovery failed: {}",
                logs(root, "resume")
            );
            break;
        }
        assert!(
            Instant::now() < end,
            "recovery deadline: {}",
            logs(root, "resume")
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn write_json(path: &Path, value: &Value) {
    let pending = path.with_extension("pending");
    let mut f = fs::File::create(&pending).unwrap();
    use std::io::Write;
    f.write_all(&serde_json::to_vec(value).unwrap()).unwrap();
    f.sync_all().unwrap();
    fs::rename(pending, path).unwrap();
}
fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn ownership_joined_sigkill_incomplete_phases_authenticated_restart() {
    if let Some(root) = std::env::var_os(CONTROL) {
        let phase: usize = std::env::var("COGLET_PRIVATE_CRASH_PHASE")
            .unwrap()
            .parse()
            .unwrap();
        assert!(phase < PHASES.len());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            match std::env::var("COGLET_PRIVATE_CRASH_MODE").unwrap().as_str() {
                "crash" => crash_child(Path::new(&root), phase).await,
                "resume" => resume_child(Path::new(&root), phase).await,
                other => panic!("unknown child mode {other}"),
            }
        });
        return;
    }
    run_all_phases();
}
pub(super) fn run_all_phases() {
    for (phase, name) in PHASES.iter().enumerate() {
        let root = tempfile::tempdir().unwrap();
        let mut child = spawn(root.path(), phase, "crash");
        wait_ready(&mut child, root.path());
        let before = read_json(&root.path().join("ready.json"));
        assert_eq!(before["phase"], *name);
        assert_eq!(before["pid"], child.0.id());
        // Child::kill is SIGKILL on Unix: prove this was not a clean close or
        // a child assertion failure masquerading as the requested crash.
        child.0.kill().unwrap();
        let status = child.0.wait().unwrap();
        assert_eq!(status.signal(), Some(9), "{status:?}");
        let mut resumed = spawn(root.path(), phase, "resume");
        wait_success(&mut resumed, root.path());
        let after = read_json(&root.path().join("recovered.json"));
        assert_eq!(after["phase"], *name);
        assert_eq!(after["pid"], resumed.0.id());
        assert_ne!(before["pid"], after["pid"]);
        assert_eq!(after["preparation"], before["preparation"]);
        assert_eq!(after["old_history"], before["old_history"]);
        assert_eq!(after["old_log"], before["old_log"]);
        println!(
            "SIGKILL signal=9 phase={name} original_pid={} recovered_pid={} same durable roots, retained artifacts and authenticated owner/leakage controls passed",
            before["pid"], after["pid"]
        );
    }
}

fn identities() -> Fx {
    let mut fx = Fx::new();
    fx.hub = key(61);
    fx.dev_a = key(62);
    fx.dev_b = key(63);
    fx
}
fn actors() -> (String, String, String) {
    (cog(&key(21)), cog(&key(22)), cog(&key(23)))
}
fn kernel(root: &Path, fx: &Fx) -> Kernel {
    fs::create_dir_all(root).unwrap();
    Kernel::open(root, fx.hub.public(), Arc::new(|| Some(1))).unwrap()
}
fn host_snapshot(host: &Host) -> Value {
    json!({"root":host.root.path(),"target":host.target,"setup":host.setup})
}
fn recover_host(fx: &Fx, snapshot: &Value, device: &SecretKey) -> Host {
    let root = HostRoot {
        path: PathBuf::from(snapshot["root"].as_str().unwrap()),
        _guard: None,
    };
    let target = snapshot["target"].as_str().unwrap().to_owned();
    let config = Host::config(fx, &target, device, root.path());
    // No install, owner provisioning, actor binding, delegation admission,
    // adapter grant or copying/reconstructing runtime state on this path.
    let handler = Arc::new(
        DeviceHandler::new(
            config.clone(),
            Authority::open(root.path().join("authority.db")).unwrap(),
            root.path().join("no-validator"),
            Arc::new(|| Some(1)),
        )
        .unwrap(),
    );
    Host {
        root,
        key: device.clone(),
        target,
        setup: snapshot["setup"].clone(),
        config,
        handler,
        gate: Arc::new(Gate::default()),
    }
}
fn router_state(root: &Path) -> Value {
    let db = Connection::open(root.join("kernel.db")).unwrap();
    let transfer: String = db.query_row(
        "SELECT json_object('terms',terms,'state',state,'acks',ack_digests,'actor',actor,'commit_actor',commit_actor) FROM private_transfer WHERE transfer_id=?1",
        [id(970)], |r| r.get(0),
    ).unwrap();
    let audits: Vec<String> = db
        .prepare("SELECT record FROM audit ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    json!({"transfer":serde_json::from_str::<Value>(&transfer).unwrap(),"audits":audits})
}
async fn check_router(k: &Kernel, fx: &Fx, phase: usize) {
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!(p.owner, if phase < 4 { cog(&fx.a) } else { cog(&fx.b) });
    assert_eq!(p.epoch, if phase < 4 { 1 } else { 2 });
    assert_eq!(p.fenced, phase < 4);
    assert_eq!(
        p.kinds,
        if phase < 4 {
            vec!["speech.end", "speech.start"]
        } else {
            vec!["speech.start"]
        }
    );
}
fn check_retained_artifacts(
    snapshot: &Value,
    source: &str,
    phase: usize,
    old: bool,
    before: &Value,
) {
    let target = snapshot["target"].as_str().unwrap();
    let path = Path::new(snapshot["root"].as_str().unwrap())
        .join("wal")
        .join(coglet_runtime::digest(target.as_bytes()))
        .join("state.wal");
    // No handler is alive yet. Inspect with the actual WAL checksum/recovery
    // parser, not a byte search or a signature regenerated with a retained key.
    let wal = coglet_runtime::DurableStore::open(&path).unwrap();
    let binding = &wal.state().unwrap()["private_bindings"][source];
    assert!(binding.is_object());
    let acknowledged = phase >= if old { 2 } else { 3 };
    if acknowledged {
        let applied = phase >= if old { 5 } else { 6 };
        let retained = if applied {
            &binding["completed"][id(970)]
        } else {
            &binding["pending"]
        };
        let ack_index = usize::from(!old);
        assert_eq!(
            retained["ack"], before["acks"][ack_index],
            "ACK must already exist in the recovered WAL BEFORE replay"
        );
        assert_eq!(retained["preparation"], before["preparation"]);
        if applied {
            assert_eq!(retained["commit"], before["certificate"]);
        }
    } else if old && phase == 1 {
        assert!(binding["pending"].is_object());
        assert!(
            binding["pending"]["ack"].is_null(),
            "held publication must have no retained ACK at crash"
        );
        assert_eq!(binding["pending"]["preparation"], before["preparation"]);
    }
}
async fn status(host: &Host, source: &str) -> Value {
    let s = host
        .handler
        .private_status(&host.target, source)
        .await
        .unwrap()
        .unwrap();
    json!({"epoch":s.epoch,"state":format!("{:?}",s.state),"kinds":s.kinds,"actors":s.actors,"transfer_id":s.transfer_id})
}
fn history(host: &Host) -> Value {
    json!(
        host.handler
            .share_service(&host.target)
            .unwrap()
            .lock()
            .unwrap()
            .records()
    )
}
fn log_bytes(host: &Host) -> String {
    hex::encode(
        host.handler
            .share_service(&host.target)
            .unwrap()
            .lock()
            .unwrap()
            .read_log(0, 65536)
            .unwrap(),
    )
}
async fn fresh_owner(fx: &Fx, host: &Host, bob: &str) -> u64 {
    host.handler
        .bind_private_actor(&host.target, &fx.source, 2, bob)
        .await
        .unwrap();
    let probe = SurfaceSession::with_service(
        SurfaceBinding::new(fx.source.clone(), vec![host.target.clone()]).unwrap(),
        host.handler.share_service(&host.target).unwrap(),
    )
    .unwrap();
    assert_eq!(
        probe.grant_epoch(),
        0,
        "transfer/restart/actor binding cannot issue adapter grant"
    );
    drop(probe);
    host.commit_private(fx)
}
async fn crash_child(root: &Path, phase: usize) {
    let fx = identities();
    let router_root = root.join("router");
    let k = kernel(&router_root, &fx);
    let mut a = fx.reg_a();
    a.delegation = delegation(&fx, &fx.a, &fx.dev_a);
    let mut b = fx.reg_b();
    b.delegation = delegation(&fx, &fx.b, &fx.dev_b);
    k.register(a).await.unwrap();
    k.register(b).await.unwrap();
    let (alice, bob, subscriber) = actors();
    let scopes = [alice.clone(), bob.clone(), subscriber.clone()];
    let old = Host::new(&fx, &fx.a, &fx.dev_a, &scopes);
    let new = Host::new(&fx, &fx.b, &fx.dev_b, &scopes);
    old.handler
        .provision_private_owner(
            &old.target,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([alice.clone()]),
        )
        .await
        .unwrap();
    new.handler
        .provision_private_observer(&new.target, &fx.source, 1)
        .await
        .unwrap();
    let step = old.commit_private(&fx);
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    positive(&old_link, &old, &alice, step).await;
    all_denied(&old_link, &old, &subscriber).await;
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(970, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    let mut acks = vec![];
    let mut cert: Option<Commit> = None;
    // Keep the ORIGINAL authenticated read and real receiver publication alive
    // at cut 1. It has reached the reply poll, not a fabricated pending future.
    let mut held_stream = None;
    let mut preparing = None;
    if phase == 1 {
        old.gate.hold.store(true, Ordering::SeqCst);
        let (mut send, recv) = old_link.connection.open_bi().await.unwrap();
        coglet_proto::wire::write_frame(&mut send, &request(&old, "manage.read", &alice, 924))
            .await
            .unwrap();
        send.finish().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !old.gate.entered.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        held_stream = Some((send, recv));
        old.handler.pin_private_transfer(&prep).await.unwrap();
        let (h, p, key) = (old.handler.clone(), prep.clone(), old.key.clone());
        preparing = Some(tokio::spawn(async move {
            h.prepare_private_transfer(&p, &key).await
        }));
        tokio::time::timeout(Duration::from_secs(5), async {
            while status(&old, &fx.source).await["state"] != "Fenced" {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), preparing.as_mut().unwrap())
                .await
                .is_err(),
            "ACK escaped held publication before SIGKILL"
        );
    }
    if phase >= 2 {
        old.handler.pin_private_transfer(&prep).await.unwrap();
        acks.push(
            old.handler
                .prepare_private_transfer(&prep, &old.key)
                .await
                .unwrap(),
        );
    }
    if phase >= 3 {
        new.handler.pin_private_transfer(&prep).await.unwrap();
        acks.push(
            new.handler
                .prepare_private_transfer(&prep, &new.key)
                .await
                .unwrap(),
        );
    }
    if phase < 3 {
        assert!(
            k.commit_private_transfer("admin", &id(970), &acks, &fx.hub)
                .await
                .is_err(),
            "missing participant cannot commit"
        );
    }
    if phase >= 4 {
        cert = Some(
            k.commit_private_transfer("admin", &id(970), &acks, &fx.hub)
                .await
                .unwrap(),
        );
    }
    if phase >= 5 {
        old.handler
            .commit_private_transfer(cert.as_ref().unwrap())
            .await
            .unwrap();
    }
    let fresh_step = if phase == 6 {
        new.handler
            .commit_private_transfer(cert.as_ref().unwrap())
            .await
            .unwrap();
        denial(
            &new_link
                .session
                .request(request(&new, "manage.read", &bob, 925))
                .await
                .unwrap(),
        );
        let step = fresh_owner(&fx, &new, &bob).await;
        positive(&new_link, &new, &bob, step).await;
        all_denied(&new_link, &new, &subscriber).await;
        Some(step)
    } else {
        None
    };
    if phase >= 2 {
        all_denied(&old_link, &old, &alice).await;
    }
    if let Some((_, recv)) = held_stream.as_mut() {
        let mut byte = [0u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(50), recv.read(&mut byte))
                .await
                .is_err(),
            "held authenticated read must still have disclosed zero bytes before SIGKILL"
        );
        assert!(
            !preparing.as_ref().unwrap().is_finished(),
            "ACK cannot complete while the original read worker remains held"
        );
    }
    check_router(&k, &fx, phase).await;
    let router_state = router_state(&router_root);
    assert_eq!(
        router_state["transfer"]["state"],
        if phase < 4 { "prepared" } else { "committed" }
    );
    let witness = json!({
        "router_state":router_state,
        "pid":std::process::id(),"phase":PHASES[phase],"router":router_root,
        "old":host_snapshot(&old),"new":host_snapshot(&new),
        "old_status":status(&old,&fx.source).await,"new_status":status(&new,&fx.source).await,
        "old_history":history(&old),"old_log":log_bytes(&old),
        "preparation":hex::encode(prep.encode()),"acks":acks.iter().map(|a|hex::encode(a.encode())).collect::<Vec<_>>(),
        "certificate":cert.map(|c|hex::encode(c.encode())),"fresh_step":fresh_step,"old_step":step
    });
    write_json(&root.join("ready.json"), &witness);
    // Await parent SIGKILL while router, both handlers, sessions and (at cut1)
    // held read/draining preparation are still live. Never exit successfully.
    let _keep = (&old_link, &new_link, &held_stream, &preparing, &k);
    std::future::pending::<()>().await;
}
async fn resume_child(root: &Path, phase: usize) {
    let before = read_json(&root.join("ready.json"));
    assert_ne!(before["pid"], std::process::id());
    let fx = identities();
    let router_root = Path::new(before["router"].as_str().unwrap());
    let k = kernel(router_root, &fx);
    // Inspect the recovered decision/receipt/audit BEFORE any prepare/commit
    // retry: deterministic re-signing cannot stand in for durable custody.
    check_router(&k, &fx, phase).await;
    assert_eq!(
        router_state(router_root),
        before["router_state"],
        "router receipt/audit must already survive SIGKILL BEFORE replay"
    );
    check_retained_artifacts(&before["old"], &fx.source, phase, true, &before);
    check_retained_artifacts(&before["new"], &fx.source, phase, false, &before);
    let old = recover_host(&fx, &before["old"], &fx.dev_a);
    let new = recover_host(&fx, &before["new"], &fx.dev_b);
    assert_eq!(
        status(&old, &fx.source).await,
        before["old_status"],
        "old durable binding must survive SIGKILL exactly"
    );
    assert_eq!(
        status(&new, &fx.source).await,
        before["new_status"],
        "new durable binding must survive SIGKILL exactly"
    );
    assert_eq!(history(&old), before["old_history"]);
    assert_eq!(log_bytes(&old), before["old_log"]);
    let (alice, bob, subscriber) = actors();
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    if phase == 0 {
        // Router prepare alone cannot revoke a runtime that has not received it.
        positive(
            &old_link,
            &old,
            &alice,
            before["old_step"].as_u64().unwrap(),
        )
        .await;
    } else {
        all_denied(&old_link, &old, &alice).await;
    }
    if phase == 6 {
        positive(
            &new_link,
            &new,
            &bob,
            before["fresh_step"].as_u64().unwrap(),
        )
        .await;
        all_denied(&new_link, &new, &subscriber).await;
    } else {
        denial(
            &new_link
                .session
                .request(request(&new, "manage.read", &bob, 925))
                .await
                .unwrap(),
        );
    }
    let prep = Preparation::decode(&hex::decode(before["preparation"].as_str().unwrap()).unwrap())
        .unwrap();
    assert_eq!(
        k.prepare_private_transfer(
            "admin",
            fx.req(970, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub
        )
        .await
        .unwrap()
        .encode(),
        prep.encode()
    );
    let mut acks = vec![];
    if phase < 4 {
        // Retained local approvals at cut1/2/3 are exercised BEFORE re-pinning;
        // no startup provisioning may substitute for their durable custody.
        if phase == 0 {
            old.handler.pin_private_transfer(&prep).await.unwrap();
        }
        let old_ack = old
            .handler
            .prepare_private_transfer(&prep, &old.key)
            .await
            .unwrap();
        if phase < 3 {
            new.handler.pin_private_transfer(&prep).await.unwrap();
        }
        let new_ack = new
            .handler
            .prepare_private_transfer(&prep, &new.key)
            .await
            .unwrap();
        acks.extend([old_ack, new_ack]);
        for (i, retained) in before["acks"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                hex::encode(acks[i].encode()),
                retained.as_str().unwrap(),
                "same retained preparation must produce identical genuine ACK"
            );
        }
    } else {
        acks = before["acks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| Ack::decode(&hex::decode(v.as_str().unwrap()).unwrap()).unwrap())
            .collect();
    }
    let cert = k
        .commit_private_transfer("admin", &id(970), &acks, &fx.hub)
        .await
        .unwrap();
    if let Some(prior) = before["certificate"].as_str() {
        assert_eq!(hex::encode(cert.encode()), prior);
    }
    let committed_state = router_state(router_root);
    check_router(&k, &fx, 6).await;
    if phase >= 4 {
        assert_eq!(
            committed_state, before["router_state"],
            "terminal retry cannot rewrite the durable router decision or add audit"
        );
    }
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    all_denied(&old_link, &old, &alice).await;
    let fresh_step = if phase == 6 {
        before["fresh_step"].as_u64().unwrap()
    } else {
        fresh_owner(&fx, &new, &bob).await
    };
    positive(&new_link, &new, &bob, fresh_step).await;
    for actor in [&alice, &subscriber] {
        all_denied(&new_link, &new, actor).await;
    }
    assert!(
        new.handler
            .bind_private_actor(&new.target, &fx.source, 1, &alice)
            .await
            .is_err()
    );
    // Both restored runtimes still have only the explicitly installed methods;
    // neither artifact retry nor process restart installs a new peer grant.
    for host in [&old, &new] {
        assert_eq!(
            count(
                &Connection::open(host.root.path().join("authority.db")).unwrap(),
                "SELECT count(*) FROM proto_grants"
            ),
            METHODS.len() as i64
        );
    }
    assert_eq!(history(&old), before["old_history"]);
    assert_eq!(log_bytes(&old), before["old_log"]);
    assert_eq!(
        k.commit_private_transfer("admin", &id(970), &acks, &fx.hub)
            .await
            .unwrap()
            .encode(),
        cert.encode()
    );
    assert_eq!(
        router_state(router_root),
        committed_state,
        "identical final router retry must be lookup-only"
    );
    write_json(
        &root.join("recovered.json"),
        &json!({"phase":PHASES[phase],"pid":std::process::id(),"preparation":hex::encode(prep.encode()),"old_history":history(&old),"old_log":log_bytes(&old)}),
    );
    old_link.close().await;
    new_link.close().await;
}
