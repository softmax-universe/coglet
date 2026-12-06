//! Installed origin AND executor adapters. Real native daemons and iroh;
//! synthetic WAT and fixture transport driver, NOT the Softmax/Face/provider slice.
use super::adapter_slice::fixture;
use super::*;
#[path = "work_compiled_face.rs"]
mod compiled_face;
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    process::{Child, Command, Stdio},
};
struct Installed(Child);
impl Installed {
    fn start(node: &Node, role: WorkRole, coglet: &str, daemon: &fixture::Daemon) -> Self {
        let root = node.path.parent().unwrap();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = daemon.dir.path().join("sock/control");
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        let config = root.join("installed.json");
        std::fs::write(
            &config,
            serde_json::to_vec(&json!({"work_adapter":{
            "role":role,"surface":fixture::SURFACE,"coglet":coglet,"socket":socket,
            "runtime_uid":unsafe {libc::geteuid()},"adapter_clock_at_start_us":777_000,
            "grant_expires_us":100_000_000,"runtime_epoch_at_start_us":1_000_000,
            "lifetime_s":120}}))
            .unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("serve")
            .arg(root)
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut owned = Self(child);
        let stdout = owned.0.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut ready = String::new();
            let r = BufReader::new(stdout).read_line(&mut ready);
            let _ = tx.send((r, ready));
        });
        let (r, ready) = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("hub readiness timeout");
        r.unwrap();
        assert!(ready.contains("\"hub\""), "readiness: {ready:?}");
        owned
    }
    fn stop(&mut self) {
        unsafe { libc::kill(self.0.id() as i32, libc::SIGINT) };
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(s) = self.0.try_wait().unwrap() {
                assert!(s.success());
                break;
            }
            assert!(std::time::Instant::now() < until, "hub shutdown timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Installed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires native-engine cogletd; installed adapters, synthetic WAT and fixture peer driver"]
async fn installed_origin_and_executor_services_deliver_two_native_daemon_peer_round_trip() {
    let env = Env::new().await;
    let live = drive::LiveDriver::new(
        Arc::new(|| WorkClock {
            unix_s: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            ),
            logical_us: Some(1_000_000),
        }),
        Some(0),
        drive::LiveLimits::default(),
    )
    .unwrap();
    let req = env.request("61", 20_000_000);
    let id = req["request"].as_str().unwrap();
    // Distinct correlation deliberately differs from the request ID.
    let corr = "92".repeat(16);
    let action = json!({"coglet":env.face,"id":id,"capability":"intent.request","args":req,"deadline":50_000_000u64,"correlation_id":corr});
    let complete = env.complete(&req, "succeeded");
    let completion = json!({"coglet":env.exec,"id":"93".repeat(16),"capability":"intent.complete","args":complete,"deadline":50_000_000u64,"correlation_id":id});
    let origin_setup = fixture::setup(&env.face, &fixture::guest(&action), &action);
    let exec_setup = fixture::setup(&env.exec, &fixture::guest(&completion), &completion);
    assert_eq!(origin_setup["initial_actions"], json!([]));
    assert_eq!(exec_setup["initial_actions"], json!([]));
    assert_eq!(exec_setup["initial_timers"], json!([]));
    let mut origin = fixture::Daemon::start(&env.face, &origin_setup);
    let mut executor = fixture::Daemon::start(&env.exec, &exec_setup);
    let mut a = Installed::start(&env.a, WorkRole::Origin, &env.face, &origin);
    let mut b = Installed::start(&env.b, WorkRole::Executor, &env.exec, &executor);
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, id).unwrap(),
        None
    );
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while env
        .a()
        .work_router_state(WorkRole::Origin, id)
        .unwrap()
        .is_none()
    {
        assert!(std::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        live.dispatch(
            &env.a.store,
            &env.sess_a,
            WorkRole::Origin,
            id,
            MsgKind::Request
        )
        .await
        .unwrap()
        .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.into())
    );
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while env
        .b()
        .work_router_state(WorkRole::Executor, id)
        .unwrap()
        .as_deref()
        != Some("terminal")
    {
        assert!(std::time::Instant::now() < until, "no native completion");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        live.dispatch(
            &env.b.store,
            &env.sess_b,
            WorkRole::Executor,
            id,
            MsgKind::Report
        )
        .await
        .unwrap()
        .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.a().work_router_ingest_inbox(true).unwrap(),
        Ingested::Report {
            request: id.into(),
            terminal: true
        }
    );
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while env
        .a()
        .work_router_state(WorkRole::Origin, id)
        .unwrap()
        .as_deref()
        != Some("reported")
    {
        assert!(
            std::time::Instant::now() < until,
            "installed origin never reported"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Give the live native runtime time to consume frames; WAL assertions below
    // independently require actual event admission, not only sender state.
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Assignment terminal/returned state and a fully transmitted frame are NOT
    // AF_UNIX receiver acknowledgements. The installed executor still owns its
    // durable publication until actual service exit and fd close.
    let publications = || {
        rusqlite::Connection::open(&env.b.path)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM proto_publications WHERE active=1",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(
        publications(),
        1,
        "installed executor owner after native completion"
    );
    assert!(matches!(
        env.b().peering_latch_local_kill(),
        Err(Error::Unavailable)
    ));
    a.stop();
    b.stop();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while publications() != 0 {
        assert!(
            std::time::Instant::now() < until,
            "actual executor owner never retired"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    env.b().peering_latch_local_kill().unwrap();
    origin.stop();
    executor.stop();
    for (d, expected, capability) in [
        (&origin, 2, "intent.request"),
        (&executor, 2, "intent.complete"),
    ] {
        let wal = coglet_runtime::DurableStore::open(&d.dir.path().join("state.wal")).unwrap();
        let emitted: Vec<_> = wal
            .records()
            .iter()
            .filter(|r| {
                r["actions"]
                    .as_array()
                    .is_some_and(|aa| aa.iter().any(|a| a["capability"] == capability))
            })
            .collect();
        assert_eq!(
            emitted.len(),
            1,
            "actual native guest emission, not seeded action"
        );
        assert_eq!(emitted[0]["status"], "committed");
        assert!(emitted[0]["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(
            emitted[0]["engine"]["build"],
            "0e47872fb4e57833dbeccf7c312a406fa2dac2bc+cumulative-v1"
        );
        if capability == "intent.complete" {
            assert!(
                emitted[0]["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["kind"] == "intent.assign")
            );
        } else {
            assert!(
                wal.records()
                    .iter()
                    .any(|r| r["events"].as_array().is_some_and(|ee| ee
                        .iter()
                        .any(|e| e["kind"] == "intent.report" && e["correlation_id"] == corr))),
                "report retained original speech correlation"
            );
        }
        assert_eq!(
            wal.state().unwrap()["surface_sequences"][fixture::SURFACE][0],
            expected
        );
    }
    assert_eq!(
        env.a()
            .work_router_state(WorkRole::Origin, id)
            .unwrap()
            .as_deref(),
        Some("reported")
    );
    env.close().await;
}
