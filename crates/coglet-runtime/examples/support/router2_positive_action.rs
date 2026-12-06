//! Production Kernel action sender, actual DeviceHandler and semantic SDK adapter.
//! Local signed install/start are prerequisites, not lifecycle sender qualification.
use super::*;

use coglet_surface_rust::{
    Config, ExpressionState, GrantSpec, SemanticBackend, SpeechConfig, Surface,
};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::sync::atomic::AtomicBool;
#[path = "router2_positive_action_oracle.rs"]
mod custody_oracle;
#[path = "router2_semantic_socket.rs"]
mod semantic_socket;
#[path = "../../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql_snapshot;

const CAP: &str = "expression.set_expression";
const RESOURCE: &str = "display.face";

pub async fn run(case: &str) -> Result<(), Error> {
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let inputs: Vec<Value> = fixture["steps"]
        .as_array()
        .ok_or("steps")?
        .iter()
        .filter_map(|s| s.get("send").cloned())
        .collect();
    let mut root = handler_trace::Custody::new()?;
    let router = Backend::start().await?;
    let hub = router.addr().id;
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[5; 32]))
        .bind()
        .await?;
    let device = endpoint.id();
    let key = SecretKey::from_bytes(&[3; 32]);
    let target = format!("coglet:{}", key.public());
    let actor = format!("hub:{hub}");
    let ticket = inputs[0]["context"]["ticket"].as_str().map(str::to_owned);
    let methods = [
        "manage.patch",
        "hub.install",
        "hub.start",
        "hub.receipt",
        "hub.actions",
        "hub.events",
        "hub.health",
    ];
    let grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 1000,
            generation: 7,
        })
        .collect();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),"coglet":target,"generation":9,"expires":NOW+1000,"methods":methods});
    let delegation = json!({"signature":hex::encode(key.sign(&signing::preimage("delegation", &statement)?).to_bytes()),"statement":statement,"signer":key.public().to_string()});
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let invite = router
        .kernel()
        .invite(device, Duration::from_secs(60), grants.clone())
        .await?;
    router
        .kernel()
        .register(coglet_hub::Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 7,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![coglet_hub::ActionGrant {
                actor: actor.clone(),
                ticket: ticket.clone(),
                capability: CAP.into(),
            }],
        })
        .await?;
    let authority_path = root.path().join("authority.db");
    let authority = Authority::open(&authority_path)?;
    authority.open_window(Duration::from_secs(60))?;
    let invite_hub = authority.issue_invite(hub, Duration::from_secs(60), grants.clone())?;
    authority.enroll(hub, Some(&invite_hub))?;
    grant_for(&authority, hub, &grants, &actor)?;
    if ticket.is_some() {
        let scope = Scope {
            actor: actor.clone(),
            ticket: ticket.clone(),
        };
        for grant in &grants {
            authority.provision_scope(hub, &scope, grant)?;
        }
    }
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    drop(authority);
    std::fs::write(root.path().join("kill.json"), b"{\"latched\":false}")?;
    let expected = expectation(&counter_wasm_path()?)?;
    let pin: TargetPin = serde_json::from_value(
        json!({"grant_generation":7,"delegation_generation":9,"native_schedule":expected["schedule"]}),
    )?;
    let config = DeviceConfig {
        hub,
        device,
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[CAP],"resources":[RESOURCE]}),
        kill_switch: Some(root.path().join("kill.json")),
        targets: BTreeMap::from([(target.clone(), pin)]),
        adapter: None,
        profile: None,
    };
    let handler = Arc::new(DeviceHandler::new(
        config,
        Authority::open(&authority_path)?,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let serving = tokio::spawn(
        device_session
            .clone()
            .serve(Arc::new(handler_trace::Observed {
                inner: handler.clone(),
                trace: root.trace.clone(),
            })),
    );
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":5000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("enrollment failed".into());
    }
    let connection = router.connection(device).await.ok_or("connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &target, &expected)?;
    let staged = transfer(&connection,json!({"method":"manage.patch","target":target,"correlation_id":"01".repeat(16),"timeout_ms":10000,"context":{"actor":actor},"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))}}),&patch).await?;
    if staged["result"]["state"] != "applied" {
        return Err(format!("patch setup: {staged}").into());
    }
    let installed = unary(&connection,json!({"method":"hub.install","target":target,"correlation_id":"02".repeat(16),"timeout_ms":10000,"context":{"actor":actor},"params":{"initial":revision,"delegation":delegation}})).await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("install setup: {installed}").into());
    }
    let started = unary(&connection,json!({"method":"hub.start","target":target,"correlation_id":"03".repeat(16),"timeout_ms":10000,"context":{"actor":actor},"params":{}})).await?;
    if started["result"]["state"] != "applied" {
        return Err(format!("start setup: {started}").into());
    }
    let service = handler.share_service(&target).ok_or("service")?;
    let surface = format!("surface:{}", "bc".repeat(32));
    let root_fd = std::fs::File::open(root.path())?;
    #[cfg(target_os = "linux")]
    let socket = std::path::PathBuf::from(format!("/proc/self/fd/{}/ad/s", root_fd.as_raw_fd()));
    #[cfg(not(target_os = "linux"))]
    let socket = root.path().join("ad/s");
    let uid = unsafe { libc::geteuid() };
    let mut adapter_config = Config::new(&surface);
    adapter_config.bound_coglets = vec![target.clone()];
    adapter_config.runtime_uid = Some(uid);
    adapter_config.grants = vec![GrantSpec {
        coglet: target.clone(),
        operations: vec![CAP.into()],
        resources: vec![RESOURCE.into()],
        expires: 1_000_000_000,
    }];
    let speech = SpeechConfig::from_json(
        &json!({"stt":{"placement":"surface","route":"local"},"tts":{"placement":"hub","route":"voice"},"barge":"stop","session_mode":"text"}),
    )?;
    let semantic = SemanticBackend::new(speech, ExpressionState::default());
    let adapter = Surface::open(
        adapter_config,
        &root.path().join("adapter"),
        semantic.clone(),
    )?;
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut first = None;
    // Local policy isolation is asserted as typed Kernel refusal, never encoded
    // into a manufactured wire error. All independent durable baselines and the
    // actual handler callback trace must remain identical before the positive.
    let kernel_db = router.state_path().join("kernel.db");
    let baseline = (
        std::fs::read(&wal)?,
        sql_snapshot::dump(&kernel_db)?,
        sql_snapshot::dump(&authority_path)?,
        root.trace.snapshot(),
        semantic.state(0),
    );
    for field in ["actor", "ticket", "capability", "target"]
        .into_iter()
        .chain(ticket.is_some().then_some("missing-ticket"))
    {
        let mut action = inputs[0]["params"]["action"].clone();
        let mut context = inputs[0]["context"].clone();
        let mut requested_target = target.clone();
        match field {
            "actor" => {
                context["actor"] =
                    json!(format!("hub:{}", SecretKey::from_bytes(&[4; 32]).public()))
            }
            "ticket" => context["ticket"] = json!("88".repeat(16)),
            "missing-ticket" => {
                context.as_object_mut().ok_or("context")?.remove("ticket");
            }
            "capability" => action["capability"] = json!("expression.state"),
            "target" => {
                requested_target = format!("coglet:{}", SecretKey::from_bytes(&[6; 32]).public());
                action["coglet"] = json!(requested_target);
            }
            _ => unreachable!(),
        }
        if !matches!(
            router
                .kernel()
                .prepare_action(&requested_target, action, context, Some(0))
                .await,
            Err(coglet_hub::Error::Denied)
        ) {
            return Err(format!("sender did not isolate {field}").into());
        }
        sql_snapshot::identical(&baseline.1, &sql_snapshot::dump(&kernel_db)?)?;
        sql_snapshot::identical(&baseline.2, &sql_snapshot::dump(&authority_path)?)?;
        if std::fs::read(&wal)? != baseline.0
            || root.trace.snapshot() != baseline.3
            || semantic.state(0) != baseline.4
        {
            return Err(format!("sender {field} refusal had receiver effect").into());
        }
    }
    // The live action mapping cannot substitute for the exact peer grant.
    // Preserve SQLite values, including their storage types, rather than
    // reconstructing expiry/generation from the fixture's semantic grant.
    let db = rusqlite::Connection::open(&kernel_db)?;
    let predicate = "peer=?1 AND method='hub.actions' AND target=?2";
    let mut query = db.prepare(&format!("SELECT * FROM proto_grants WHERE {predicate}"))?;
    let columns = query.column_count();
    let saved: Vec<rusqlite::types::Value> = query
        .query_row(rusqlite::params![device.to_string(), target], |r| {
            (0..columns).map(|c| r.get(c)).collect()
        })?;
    drop(query);
    if db.execute(
        &format!("DELETE FROM proto_grants WHERE {predicate}"),
        rusqlite::params![device.to_string(), target],
    )? != 1
    {
        return Err("exact action grant withdrawal did not select one row".into());
    }
    let result: Result<(), Error> = async {
        let withdrawn = sql_snapshot::dump(&kernel_db)?;
        if !matches!(
            router
                .kernel()
                .prepare_action(
                    &target,
                    inputs[0]["params"]["action"].clone(),
                    inputs[0]["context"].clone(),
                    Some(0),
                )
                .await,
            Err(coglet_hub::Error::Authority(
                coglet_proto::authority::AuthorityError::PermissionDenied
            ))
        ) {
            return Err(
                "sender did not return authority permission_denied without exact peer grant".into(),
            );
        }
        sql_snapshot::identical(&withdrawn, &sql_snapshot::dump(&kernel_db)?)?;
        sql_snapshot::identical(&baseline.2, &sql_snapshot::dump(&authority_path)?)?;
        if std::fs::read(&wal)? != baseline.0
            || root.trace.snapshot() != baseline.3
            || semantic.state(0) != baseline.4
        {
            return Err("missing exact action grant refusal had receiver effect".into());
        }
        Ok(())
    }
    .await;
    let placeholders = vec!["?"; columns].join(",");
    db.execute(
        &format!("INSERT INTO proto_grants VALUES({placeholders})"),
        rusqlite::params_from_iter(saved),
    )?;
    sql_snapshot::identical(&baseline.1, &sql_snapshot::dump(&kernel_db)?)?;
    sql_snapshot::identical(&baseline.2, &sql_snapshot::dump(&authority_path)?)?;
    result?;
    drop(db);
    // Start the SDK only after pre-I/O policy controls: handshake itself owns
    // legitimate clock/grant WAL writes and must not race their no-effect oracle.
    let listener = coglet_runtime::socket::SurfaceListener::bind(
        &socket,
        uid,
        coglet_runtime::SurfaceBinding::new(surface.clone(), vec![target.clone()])?,
    )?
    .with_service(service.clone())?;
    // Queue the connection before launching the blocking accept. If connect
    // fails, neither worker exists. Dropping the stream also wakes the server.
    let stream = semantic_socket::connect(&socket, uid)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let listener_job = std::thread::Builder::new().spawn(move || listener.serve_one())?;
    let adapter_job =
        std::thread::Builder::new().spawn(move || semantic_socket::drive(stream, adapter, stopped));
    let device_id = device.to_string();
    let scenario: Result<(), Error> = async {
        if let Err(error) = &adapter_job {
            return Err(format!("SDK worker startup: {error}").into());
        }
        let mut original_event = None;
        for original in &inputs {
            let frame = wire::read_frame(&mut input).await?;
            if frame != *original {
                return Err("neutral request changed".into());
            }
            let action = frame["params"]["action"].clone();
            let id = action["id"].as_str().ok_or("id")?;
            if frame["method"] != "hub.actions"
                || frame["target"] != target
                || frame["correlation_id"] != id
            {
                return Err("action request identity".into());
            }
            let before = std::fs::read(&wal)?;
            let replay = first.is_some();
            let trace_before = replay.then(|| root.trace.snapshot());
            let prepared = router
                .kernel()
                .prepare_action(&target, action.clone(), frame["context"].clone(), Some(0))
                .await?;
            if prepared != frame {
                return Err(format!("producer envelope differs: {prepared}").into());
            }
            let service_clock = service.clone();
            let reply = router
                .kernel()
                .dispatch_action_with_clock(
                    &target,
                    id,
                    router.session(device).await.ok_or("session")?,
                    Arc::new(move || service_clock.lock().ok()?.supervised_now().ok()),
                )
                .await?;
            let accept = json!({"type":"reply","correlation_id":id,"result":{"id":id,"correlation_id":action["correlation_id"],"accepted":true}});
            if reply != accept {
                return Err(format!("semantic acceptance differs: {reply}").into());
            }
            if replay && (first.as_ref() != Some(&reply) || std::fs::read(&wal)? != before) {
                return Err("cached sender retry changed receiver WAL or reply".into());
            }
            if trace_before.is_some_and(|before| root.trace.snapshot() != before) {
                return Err("cached sender retry invoked the receiver".into());
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if service
                        .lock()
                        .unwrap()
                        .incoming_action_outcome(id)
                        .is_some()
                    {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await?;
            let want_effect = (
                action["args"]["expression"]
                    .as_str()
                    .ok_or("expression")?
                    .to_owned(),
                action["args"]["intensity"].as_u64().ok_or("intensity")?,
                action["args"]["duration_ms"].as_u64().ok_or("duration")?,
            );
            if semantic.state(0) != want_effect {
                return Err("independent semantic effect mismatch".into());
            }
            let payload = json!({"id":id,"correlation_id":action["correlation_id"],"status":"succeeded","result":{}});
            if service.lock().unwrap().incoming_action_outcome(id) != Some(&payload) {
                return Err("original runtime outcome differs".into());
            }
            if !replay {
                let _service = service.lock().map_err(|_| "runtime service poisoned")?;
                let frames = native_oracle::read_frames(&std::fs::read(&wal)?)?;
                let state = &frames.last().ok_or("empty WAL")?.state;
                original_event = Some(custody_oracle::wal_event(state, &inputs[0])?.clone());
            }
            let sent = handler.relay_action_outcomes_once(&device_session).await?;
            if sent != usize::from(!replay) {
                return Err("relay duplicated/lost event".into());
            }
            let events = router.kernel().events(&target).await?;
            if events.len() != 1
                || events[0]["payload"] != payload
                || events[0]["source"] != target
                || events[0]["correlation_id"] != action["correlation_id"]
            {
                return Err(format!("router original event mismatch: {events:?}").into());
            }
            first = Some(reply.clone());
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        }
        custody_oracle::sql(
            &kernel_db,
            &inputs[0],
            first.as_ref().ok_or("missing reply")?,
            &device_id,
            original_event.as_ref().ok_or("missing original WAL event")?,
        )?;
        // Withdraw ONLY receiver-side hub.actions. Sender enrollment, exact action
        // policy, all neighboring receiver methods and original provenance stay live.
        let mut db = rusqlite::Connection::open(&authority_path)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Authority::revoke_grant_in(&tx, hub, "hub.actions", Some(&target), 8)?;
        tx.commit()?;
        drop(db);
        let receiver_before = (
            std::fs::read(&wal)?,
            sql_snapshot::dump(&authority_path)?,
            root.trace.snapshot(),
            semantic.state(0),
        );
        let mut denied_action = inputs[0]["params"]["action"].clone();
        denied_action["id"] = json!("e2".repeat(16));
        denied_action["correlation_id"] = json!("e3".repeat(16));
        let denied_request = router
            .kernel()
            .prepare_action(
                &target,
                denied_action,
                inputs[0]["context"].clone(),
                Some(0),
            )
            .await?;
        let clock = service.clone();
        let denied = router
            .kernel()
            .dispatch_action_with_clock(
                &target,
                &"e2".repeat(16),
                router.session(device).await.ok_or("session")?,
                Arc::new(move || clock.lock().ok()?.supervised_now().ok()),
            )
            .await?;
        let expected_denial = json!({"type":"error","correlation_id":"e2".repeat(16),"error":{"code":"permission_denied","message":"permission_denied","retryable":false}});
        if denied != expected_denial {
            return Err(format!("receiver grant refusal differed: {denied}").into());
        }
        sql_snapshot::identical(&receiver_before.1, &sql_snapshot::dump(&authority_path)?)?;
        let after_trace = root.trace.snapshot();
        if std::fs::read(&wal)? != receiver_before.0
            || semantic.state(0) != receiver_before.3
            || after_trace.len() <= receiver_before.2.len()
            || !after_trace[receiver_before.2.len()..].iter().any(|e| {
                e["phase"] == "invoked"
                    && e["method"] == "hub.actions"
                    && e["correlation_id"] == denied_request["correlation_id"]
            })
        {
            return Err("receiver-only revoke lacked actual invocation/no-effect proof".into());
        }
        custody_oracle::denied_sql(&kernel_db, &denied_request, &denied)?;
        // A new refusal must not corrupt the successful original's delivery/event
        // contents. Recheck the full independent original oracle, not only counts.
        custody_oracle::original_after_denial(
            &kernel_db,
            &inputs[0],
            first.as_ref().ok_or("missing reply")?,
            &device_id,
            original_event.as_ref().ok_or("missing original WAL event")?,
        )?;
        Ok(())
    }
    .await;
    stop.store(true, Ordering::Release);
    let joined = tokio::task::spawn_blocking(move || -> Result<(), Error> {
        let adapter = adapter_job.map(|job| job.join());
        let listener = listener_job.join();
        if let Ok(result) = adapter {
            result.map_err(|_| "adapter panic")??;
        }
        listener.map_err(|_| "listener panic")??;
        Ok(())
    })
    .await;
    serving.abort();
    let _ = serving.await;
    let drained = root.trace.drain().await;
    scenario?;
    joined??;
    if !drained {
        return Err("handler callbacks not drained".into());
    }
    let raw = std::fs::read(&wal)?;
    let frames = native_oracle::read_frames(&raw)?;
    let state = &frames.last().ok_or("empty WAL")?.state;
    custody_oracle::corruption_controls(state, &inputs[0])?;

    endpoint.close().await;
    router.close().await?;
    root.success();
    Ok(())
}
