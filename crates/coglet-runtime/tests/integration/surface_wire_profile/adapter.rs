// The real `coglet-surface-rust` adapter against the real `SurfaceListener`.

use coglet_runtime::socket::SurfaceListener;
use coglet_surface_rust as sdk;

#[derive(Default)]
struct AppBackend {
    sink: Mutex<Option<sdk::backend::Sink>>,
    executed: Mutex<Vec<String>>,
    reads: Mutex<Vec<String>>,
}
impl sdk::Backend for AppBackend {
    fn operations(&self) -> std::collections::BTreeSet<String> {
        [
            "expression.set_expression",
            "softmax.app.state",
            "softmax.app.view_changed",
            "softmax.app.navigate",
        ]
        .map(str::to_owned)
        .into()
    }
    fn bind(&self, sink: sdk::backend::Sink) {
        *self.sink.lock().unwrap() = Some(sink);
    }
    fn execute(&self, req: &sdk::ActionRequest, _: u64) -> Result<(), sdk::ApiError> {
        self.executed.lock().unwrap().push(req.op.clone());
        let sink = self.sink.lock().unwrap().clone().unwrap();
        sink.complete(&req.id, Ok(()));
        if req.op == "softmax.app.navigate" {
            sink.native(sdk::backend::Native::Extension {
                kind: "softmax.app.view_changed".into(),
                payload: json!({"revision":2,"window":"main","route":"home"}),
            });
        }
        Ok(())
    }
    fn read(&self, op: &str, _: &Value, now: u64) -> Result<sdk::ReadSnapshot, sdk::ApiError> {
        self.reads.lock().unwrap().push(op.to_owned());
        Ok(sdk::ReadSnapshot {
            value: json!({"revision":2}),
            snapshot: now,
        })
    }
}

fn adapter_config() -> sdk::Config {
    let raw = app_catalog();
    let mut cfg = sdk::Config::new(S);
    cfg.bound_coglets = vec![C.into()];
    cfg.versions = vec!["0.1".into(), "0.2".into()];
    cfg.start_clock = 1_000;
    cfg.extension_catalog = Some(catalog(&raw, ContractProfile::Surface02));
    cfg.runtime_pid = Some(std::process::id());
    cfg.grants = vec![sdk::GrantSpec {
        coglet: C.into(),
        operations: [
            "expression.set_expression",
            "softmax.app.state",
            "softmax.app.view_changed",
            "softmax.app.navigate",
        ]
        .map(str::to_owned)
        .into(),
        resources: vec!["display.face".into(), "softmax.app_control".into()],
        expires: 100_000_000,
    }];
    cfg
}

/// Serve one real adapter connection until `done`, then let the runtime drain.
/// Returns the durable state while the link is still up.
fn drive(
    env: &Env,
    service: Arc<Mutex<RuntimeService>>,
    backend: Arc<AppBackend>,
    done: impl Fn(&AppBackend) -> bool,
) -> (sdk::Advertisement, Value) {
    let path = env.dir.path().join("sock/control");
    let uid = unsafe { libc::geteuid() };
    let listener = SurfaceListener::bind(&path, uid, binding())
        .unwrap()
        .with_service(service)
        .unwrap();
    let server = std::thread::spawn(move || listener.serve_one());
    let surface = sdk::Surface::open(
        adapter_config(),
        &env.dir.path().join("surface"),
        backend.clone(),
    )
    .unwrap();
    let mut link = sdk::transport::SocketConnection::connect(&path, uid, surface, 1_000).unwrap();
    let started = Instant::now();
    let mut finished: Option<Instant> = None;
    while finished.is_none_or(|at| at.elapsed() < Duration::from_millis(500)) {
        assert!(started.elapsed() < Duration::from_secs(20), "adapter timeout");
        link.poll(1_000 + started.elapsed().as_micros() as u64)
            .unwrap();
        if finished.is_none() && done(&backend) {
            finished = Some(Instant::now());
        }
    }
    let advertised = link.peer().advertisement().clone();
    let live = env.state();
    link.disconnect(1_000 + started.elapsed().as_micros() as u64)
        .unwrap();
    server.join().unwrap().unwrap();
    (advertised, live)
}

#[test]
fn surface_rust_adapter_negotiates_02_and_exchanges_extension_traffic() {
    let env = Env::new();
    let raw = app_catalog();
    let service = env.open(&app_setup(), Some(&raw), ContractProfile::Surface02);
    let backend = Arc::new(AppBackend::default());
    let (advertised, state) = drive(&env, service, backend.clone(), |b| {
        b.executed.lock().unwrap().len() == 2 && !b.reads.lock().unwrap().is_empty()
    });
    for op in [
        "softmax.app.state",
        "softmax.app.view_changed",
        "softmax.app.navigate",
    ] {
        assert!(advertised.operations.contains(op), "{op}");
    }
    assert_eq!(*backend.reads.lock().unwrap(), ["softmax.app.state"]);
    assert_eq!(
        state["supervisor_reads"][READ]["response"]["value"],
        json!({"revision":2})
    );
    for id in [FACE, APP] {
        assert_eq!(state["dispatches"][id]["accept"]["accepted"], true, "{id}");
        assert_eq!(
            state["dispatches"][id]["outcome"]["status"], "succeeded",
            "{id}"
        );
    }
    assert!(
        state["private_events"]
            .as_object()
            .unwrap()
            .values()
            .any(|e| e["event"]["kind"] == "softmax.app.view_changed")
    );
}

#[test]
fn surface_rust_adapter_withholds_extensions_when_downgraded_to_01() {
    let env = Env::new();
    let setup = setup(ContractProfile::Surface01, &[], &[face_action()]);
    let service = env.open(&setup, None, ContractProfile::Surface01);
    let backend = Arc::new(AppBackend::default());
    let (advertised, state) = drive(&env, service, backend.clone(), |b| {
        !b.executed.lock().unwrap().is_empty()
    });
    assert_eq!(
        advertised.operations.iter().collect::<Vec<_>>(),
        ["expression.set_expression"]
    );
    assert!(backend.reads.lock().unwrap().is_empty());
    assert_eq!(
        state["dispatches"][FACE]["outcome"]["status"],
        "succeeded"
    );
}

#[test]
fn surface_rust_adapter_rejects_wrong_runtime_pid_before_hello() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let dir = env.dir.path().join("sock");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.join("control");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut cfg = adapter_config();
    cfg.runtime_pid = Some(std::process::id() + 1);
    let surface = sdk::Surface::open(
        cfg,
        &env.dir.path().join("surface"),
        Arc::new(AppBackend::default()),
    )
    .unwrap();
    let uid = unsafe { libc::geteuid() };
    let error = sdk::transport::SocketConnection::connect(&path, uid, surface, 1_000)
        .err()
        .unwrap();
    assert!(error.contains("runtime PID mismatch"), "{error}");
    let mut received = Vec::new();
    listener
        .accept()
        .unwrap()
        .0
        .read_to_end(&mut received)
        .unwrap();
    assert!(received.is_empty(), "nothing may precede authentication");
}
