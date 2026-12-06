//! Current-router2 dual-backend queued-revocation and crash-atomicity peer.
//! Raw trusted-local transport: does not qualify Kernel sender relay policy.
//!
//! A real native WAMR step holds an unresolved attempt. Ticketed and ticketless
//! `manage.write` requests queue behind it over the real wire. An operator
//! handle (a second `Authority` on the same SQLite file) then ends the exact
//! ticket or revokes the delegation. Expectations come from the Python
//! generator; the original WAL is observed before any healing or reopen. The
//! crash case SIGKILLs a real peer process between revocation and publication.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin, digest};
use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[allow(dead_code)]
#[path = "support/router2_atomicity_oracle.rs"]
mod oracle;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
const CASES: &[&str] = &[
    "queued-revocation-ticket-end",
    "queued-revocation-grant-revoked",
    "queued-revocation-crash-atomicity",
];
// Step zero commits without host effects. A later step really enters native
// WAMR and runs until its admitted wall budget; no synthetic engine or latch.
const BUSY: &str = r#"(module (memory (export "memory") 1 2)
    (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
    (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
      local.get 2 i64.const 0 i64.gt_u
      if (loop $busy i32.const 0 i32.const 0 i32.const 65536 memory.fill br $busy) end i32.const 0))"#;

/// Independent Python expectation for this case over the exact counter bytes.
fn expectation(case: &str, wasm: &Path) -> Result<Value, Error> {
    let out = std::process::Command::new("python3")
        .arg("crates/coglet-runtime/tools/generate_router2_atomicity_cases.py")
        .arg("--case")
        .arg(case)
        .arg("--wasm")
        .arg(wasm)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "independent expectation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn actor_scope(actor: &str, ticket: Option<&str>) -> Scope {
    Scope {
        actor: actor.into(),
        ticket: ticket.map(str::to_owned),
    }
}

fn tombstones(path: &Path, actor: &str, ticket: &str) -> Result<i64, Error> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(db.query_row(
        "SELECT COUNT(*) FROM proto_ended_tickets WHERE actor=?1 AND ticket=?2",
        [actor, ticket],
        |r| r.get(0),
    )?)
}

struct Fixture {
    root: PathBuf,
    expected: Value,
    hub: EndpointId,
    target: String,
    actor: String,
    config: DeviceConfig,
    authority_path: PathBuf,
    wal: PathBuf,
}

impl Fixture {
    fn new(
        root: &Path,
        expected: &Value,
        hub: EndpointId,
        device: EndpointId,
    ) -> Result<Self, Error> {
        let key = SecretKey::from_bytes(&[3; 32]);
        let target = format!("coglet:{}", key.public());
        let actor = format!("hub:{hub}");
        if target != expected["target"]
            || actor != expected["actor"]
            || hub.to_string() != expected["hub"]
        {
            return Err("fixed identities drifted from the Python-generated expectations".into());
        }
        let pin: TargetPin = serde_json::from_value(json!({
            "grant_generation": expected["grant_generation"],
            "delegation_generation": expected["delegation_generation"],
            "native_schedule": expected["schedule"],
            "manage": {"read_paths":["/data/","/logs/"],"write_paths":expected["write_paths"]},
        }))?;
        let config = DeviceConfig {
            hub,
            device,
            wal_root: root.join("wal"),
            quarantine: root.join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":target,"operations":[],"resources":[]}),
            kill_switch: Some(root.join("kill.json")),
            targets: BTreeMap::from([(target.clone(), pin)]),
            adapter: None,
            profile: None,
        };
        let wal = root
            .join("wal")
            .join(digest(target.as_bytes()))
            .join("state.wal");
        Ok(Self {
            root: root.to_owned(),
            expected: expected.clone(),
            hub,
            target,
            actor,
            config,
            authority_path: root.join("authority.db"),
            wal,
        })
    }

    fn handler(&self) -> Result<Arc<DeviceHandler>, Error> {
        Ok(Arc::new(DeviceHandler::new(
            self.config.clone(),
            Authority::open(&self.authority_path)?,
            self.root.join("unused-git-validator"),
            Arc::new(|| Some(NOW)),
        )?))
    }

    /// Poll the ORIGINAL WAL (never healed by the observer) until a phase holds.
    async fn wait_phase(&self, phase: &str, secs: u64) -> Result<Vec<u8>, Error> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let raw = std::fs::read(&self.wal)?;
            let last = match oracle::checkpoint(&raw, &self.expected, phase) {
                Ok(()) => return Ok(raw),
                Err(e) => e.to_string(),
            };
            if Instant::now() > deadline {
                return Err(format!("phase {phase} was not reached: {last}").into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The operator action under test, applied to the live SQLite authority.
    fn revoke(&self, operator: &Authority, case: &str) -> Result<(), Error> {
        let ticket = self.expected["ticket"].as_str().ok_or("ticket")?;
        let before = std::fs::read(&self.wal)?;
        if case == "queued-revocation-grant-revoked" {
            // Durable higher-generation tombstone of exactly manage.write: the
            // in-flight native step (manage.step) and every other grant stay live.
            let mut db = rusqlite::Connection::open(&self.authority_path)?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            Authority::revoke_grant_in(&tx, self.hub, "manage.write", Some(&self.target), 8)?;
            tx.commit()?;
            if tombstones(&self.authority_path, &self.actor, ticket)? != 0 {
                return Err("delegation revocation must not end the ticket".into());
            }
        } else {
            if tombstones(&self.authority_path, &self.actor, ticket)? != 0 {
                return Err("ticket already ended before the operator action".into());
            }
            operator.end_ticket(&actor_scope(&self.actor, Some(ticket)))?;
            if tombstones(&self.authority_path, &self.actor, ticket)? != 1 {
                return Err("exact ticket tombstone is not durable".into());
            }
        }
        // Revocation itself writes no receiver custody: publication is the
        // receiver's own atomic WAL step.
        if std::fs::read(&self.wal)? != before {
            return Err("operator revocation changed receiver WAL directly".into());
        }
        Ok(())
    }
}

fn delegation_for(
    expected: &Value,
    key: &SecretKey,
    hub: EndpointId,
    device: EndpointId,
    target: &str,
) -> Result<(Value, Vec<Grant>), Error> {
    let methods: Vec<&str> = expected["lifecycle_methods"]
        .as_array()
        .ok_or("lifecycle methods")?
        .iter()
        .map(|m| m.as_str().ok_or("method"))
        .collect::<Result<_, _>>()?;
    let grant_generation = expected["grant_generation"]
        .as_u64()
        .ok_or("grant generation")?;
    let delegation_generation = expected["delegation_generation"]
        .as_u64()
        .ok_or("delegation generation")?;
    let grants = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.to_owned()),
            expires: NOW + 1000,
            generation: grant_generation,
        })
        .collect();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),
        "coglet":target,"generation":delegation_generation,"expires":NOW+1000,"methods":methods});
    let signature = hex::encode(
        key.sign(&signing::preimage("delegation", &statement)?)
            .to_bytes(),
    );
    Ok((
        json!({"statement":statement,"signer":key.public().to_string(),"signature":signature}),
        grants,
    ))
}

fn module_bytes(dir: &Path) -> Result<(Vec<u8>, PathBuf), Error> {
    let wasm = wat::parse_str(BUSY)?;
    let path = dir.join("busy.wasm");
    std::fs::write(&path, &wasm)?;
    Ok((wasm, path))
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    if let Ok(path) = std::env::var("COGLET_EMIT_WASM") {
        std::fs::write(path, wat::parse_str(BUSY)?)?;
        return Ok(());
    }
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    if !CASES.contains(&case.as_str()) {
        return Err("unsupported atomicity fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?.clone();
    let scratch = tempfile::tempdir()?;
    let (wasm, wasm_path) = module_bytes(scratch.path())?;
    let expected = expectation(&case, &wasm_path)?;
    if expected["wasm_sha256"] != hex::encode(Sha256::digest(&wasm)) {
        return Err("expectation was not derived from the exact counter bytes".into());
    }
    let child = std::env::var("COGLET_ATOMICITY_CHILD").is_ok();
    if case == "queued-revocation-crash-atomicity" && !child {
        return crash_parent(&expected, &steps).await;
    }
    let root = match std::env::var("COGLET_ATOMICITY_ROOT") {
        Ok(path) => PathBuf::from(path),
        Err(_) => scratch.path().join("device"),
    };
    std::fs::create_dir_all(&root)?;
    scenario(&case, &root, &expected, &steps, child).await
}

async fn scenario(
    case: &str,
    root: &Path,
    expected: &Value,
    steps: &[Value],
    child: bool,
) -> Result<(), Error> {
    let router = Backend::start().await?;
    let hub = router.addr().id;
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[5; 32]))
        .bind()
        .await?;
    let device = endpoint.id();
    let key = SecretKey::from_bytes(&[3; 32]);
    let fx = Fixture::new(root, expected, hub, device)?;
    let (delegation, grants) = delegation_for(expected, &key, hub, device, &fx.target)?;
    let mut expected = expected.clone();
    expected["delegation"] = delegation.clone();
    let expected = &expected;
    let fx = Fixture {
        expected: expected.clone(),
        ..fx
    };
    let ticket = expected["ticket"].as_str().ok_or("ticket")?.to_owned();
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let invite = router
        .kernel()
        .invite(device, Duration::from_secs(60), grants.clone())
        .await?;
    router
        .kernel()
        .register(coglet_hub::Registration {
            coglet: fx.target.clone(),
            device: device.to_string(),
            grant_generation: expected["grant_generation"].as_u64().ok_or("generation")?,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![],
        })
        .await?;
    let authority = Authority::open(&fx.authority_path)?;
    authority.open_window(Duration::from_secs(60))?;
    let invite_hub = authority.issue_invite(hub, Duration::from_secs(60), grants.clone())?;
    authority.enroll(hub, Some(&invite_hub))?;
    // The legitimate router actor (no ticket) holds every method. The ticketed
    // scope holds exactly manage.write and nothing else.
    for grant in &grants {
        authority.provision_scope(hub, &actor_scope(&fx.actor, None), grant)?;
        if grant.method == "manage.write" {
            authority.provision_scope(hub, &actor_scope(&fx.actor, Some(&ticket)), grant)?;
        }
    }
    authority.accept_delegation(hub, device, &fx.target, &delegation, || Some(NOW))?;
    drop(authority);
    std::fs::write(root.join("kill.json"), b"{\"latched\":false}")?;
    let handler = fx.handler()?;
    let operator = Authority::open(&fx.authority_path)?;
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let serving = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &fx.target, expected)?;
    let staged = transfer(
        &connection,
        json!({"correlation_id":"01".repeat(16),"method":"manage.patch","target":fx.target,"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))},"context":{"actor":fx.actor},"timeout_ms":10000}),
        &patch,
    )
    .await?;
    if staged["result"]["state"] != "applied" {
        return Err(format!("trusted-local patch staging failed: {staged}").into());
    }
    let installed = unary(
        &connection,
        json!({"correlation_id":"02".repeat(16),"method":"hub.install","target":fx.target,"params":{"initial":revision,"delegation":delegation},"context":{"actor":fx.actor},"timeout_ms":10000}),
    )
    .await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("trusted-local install failed: {installed}").into());
    }
    for name in ["start", "pause", "first"] {
        let request = expected["requests"][name].clone();
        let method = request["method"].as_str().ok_or("prerequisite method")?;
        let op = request["correlation_id"].clone();
        let reply = unary(&connection, request.clone()).await?;
        let receipt = if method == "manage.step" {
            &reply["result"]["receipt"]
        } else {
            &reply["result"]
        };
        if receipt != &json!({"operation_id":op,"state":"applied","step":0,"error":null}) {
            return Err(format!("native prerequisite {method} failed: {reply}").into());
        }
    }
    let held_connection = connection.clone();
    let held_request = expected["requests"]["hold"].clone();
    let hold = tokio::spawn(async move { unary(&held_connection, held_request).await });
    let shared = handler
        .share_service(&fx.target)
        .ok_or("missing native service")?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if shared.try_lock().is_ok_and(|s| s.has_unresolved_attempt()) {
                break Ok::<(), Error>(());
            }
            if hold.is_finished() {
                return Err("native step ended before active-attempt fence".into());
            }
            tokio::task::yield_now().await;
        }
    })
    .await??;
    // No repair/reopen/valid successor is allowed before this strict observation.
    oracle::checkpoint(&std::fs::read(&fx.wal)?, expected, "held")?;
    eprintln!("COGLET_ROUTER_READY");
    let pre_sends = expected["pre_sends"].as_u64().ok_or("pre sends")? as usize;
    let mut sent = 0usize;
    let mut hold = Some(hold);
    let mut settled = false;
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut first_reply: BTreeMap<String, (Value, Value)> = BTreeMap::new();
    for step in steps {
        if step.get("send").is_none() {
            continue;
        }
        let frame = wire::read_frame(&mut input).await?;
        let id = frame["correlation_id"]
            .as_str()
            .ok_or("correlation id")?
            .to_owned();
        sent += 1;
        if sent > pre_sends && !settled {
            settle(&fx, case, &operator, &mut hold, &ticket).await?;
            settled = true;
        } else if !settled {
            if hold.as_ref().is_none_or(|h| h.is_finished())
                || !shared
                    .lock()
                    .map_err(|_| "poisoned")?
                    .has_unresolved_attempt()
            {
                return Err("queued case lost its real active guest fence".into());
            }
        }
        let before = std::fs::read(&fx.wal)?;
        let reply = unary(&connection, frame.clone()).await?;
        if !settled {
            match first_reply.get(&id) {
                Some((original_request, original_reply)) => {
                    if original_request != &frame
                        || original_reply != &reply
                        || std::fs::read(&fx.wal)? != before
                    {
                        return Err("exact retry changed original custody".into());
                    }
                }
                None => {
                    first_reply.insert(id.clone(), (frame, reply.clone()));
                }
            }
        }
        // After revocation every wire frame is a refusal or a read: no receiver WAL effect.
        if settled && std::fs::read(&fx.wal)? != before {
            return Err(format!("post-revocation frame {id} changed receiver custody").into());
        }
        wire::write_frame(&mut output, &reply).await?;
        output.flush().await?;
    }
    if child {
        // Crash window: the operator action is durable, receipts are not published.
        oracle::checkpoint(&std::fs::read(&fx.wal)?, expected, "queued")?;
        fx.revoke(&operator, case)?;
        oracle::checkpoint(&std::fs::read(&fx.wal)?, expected, "queued")?;
        eprintln!("COGLET_CRASH_POINT");
        std::future::pending::<()>().await;
    }
    if !settled {
        settle(&fx, case, &operator, &mut hold, &ticket).await?;
    }
    drop(shared);
    serving.abort();
    match serving.await {
        Err(e) if e.is_cancelled() => {}
        other => return Err(format!("receiver retirement: {other:?}").into()),
    }
    drop(handler);
    let original = std::fs::read(&fx.wal)?;
    oracle::verify(&original, expected)?;
    // Reopen: the original WAL was checked first. A recovered receiver must not
    // republish or reclassify anything (no second append).
    let recovered = fx.handler()?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    if std::fs::read(&fx.wal)? != original {
        return Err("receiver reopen appended to settled custody".into());
    }
    drop(recovered);
    endpoint.close().await;
    router.close().await?;
    Ok(())
}

/// Operator revocation, real guest completion, then the driver's own terminal publication.
async fn settle(
    fx: &Fixture,
    case: &str,
    operator: &Authority,
    hold: &mut Option<tokio::task::JoinHandle<Result<Value, Error>>>,
    _ticket: &str,
) -> Result<(), Error> {
    let expected = &fx.expected;
    oracle::checkpoint(&std::fs::read(&fx.wal)?, expected, "queued")?;
    fx.revoke(operator, case)?;
    // Still unresolved, still queued, nothing applied: revocation alone is not publication.
    oracle::checkpoint(&std::fs::read(&fx.wal)?, expected, "queued")?;
    let hold_id = expected["requests"]["hold"]["correlation_id"]
        .as_str()
        .ok_or("hold id")?;
    let final_phase = expected["final_phase"].as_str().ok_or("final phase")?;
    let want = &expected["phases"][final_phase]["receiver"]["operations"][hold_id]["response"];
    let reply =
        tokio::time::timeout(Duration::from_secs(8), hold.take().ok_or("hold")?).await???;
    if reply != json!({"type":"reply","correlation_id":hold_id,"result":want}) {
        return Err(format!(
            "real bounded guest did not finish with its retained failure: {reply}"
        )
        .into());
    }
    fx.wait_phase(final_phase, 20).await?;
    Ok(())
}

async fn crash_parent(expected: &Value, steps: &[Value]) -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .env("COGLET_ATOMICITY_CHILD", "1")
        .env("COGLET_ATOMICITY_ROOT", root.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut child_in = child.stdin.take().ok_or("child stdin")?;
    let mut child_out = child.stdout.take().ok_or("child stdout")?;
    let stderr = child.stderr.take().ok_or("child stderr")?;
    let (mark, mut marked) = tokio::sync::mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;
        let mut lines = tokio::io::BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("{line}");
            let _ = mark.send(line);
        }
    });
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    for step in steps {
        if step.get("send").is_none() {
            continue;
        }
        let frame = wire::read_frame(&mut input).await?;
        wire::write_frame(&mut child_in, &frame).await?;
        child_in.flush().await?;
        let reply = tokio::time::timeout(Duration::from_secs(20), wire::read_frame(&mut child_out))
            .await??;
        wire::write_frame(&mut output, &reply).await?;
        output.flush().await?;
    }
    tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(line) = marked.recv().await {
            if line == "COGLET_CRASH_POINT" {
                return Ok(());
            }
        }
        Err::<(), Error>("peer exited before the crash point".into())
    })
    .await??;
    // Real SIGKILL: no destructor, flush or graceful shutdown runs in the peer.
    child.kill().await?;
    {
        use std::os::unix::process::ExitStatusExt;
        if child.wait().await?.signal() != Some(9) {
            return Err("peer was not killed by SIGKILL".into());
        }
    }
    let hub: EndpointId = expected["hub"].as_str().ok_or("hub")?.parse()?;
    let device = SecretKey::from_bytes(&[5; 32]).public();
    let key = SecretKey::from_bytes(&[3; 32]);
    let target = format!("coglet:{}", key.public());
    let mut expected = expected.clone();
    expected["delegation"] = delegation_for(&expected, &key, hub, device, &target)?.0;
    let expected = &expected;
    let fx = Fixture::new(root.path(), expected, hub, device)?;
    let ticket = expected["ticket"].as_str().ok_or("ticket")?;
    // Original bytes, before any reopen/repair: queued custody and the unresolved
    // native fence are intact and the tombstone is durable in SQLite.
    let original = std::fs::read(&fx.wal)?;
    oracle::checkpoint(&original, expected, "queued")?;
    if tombstones(&fx.authority_path, &fx.actor, ticket)? != 1 {
        return Err("exact ticket tombstone was not durable across SIGKILL".into());
    }
    // Restart: the unresolved native attempt stays fenced, so the accepted queue
    // keeps its exact custody. No receipt is invented, nothing is applied and the
    // original WAL bytes are not appended to, across several driver ticks.
    let handler = fx.handler()?;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    let recovered = std::fs::read(&fx.wal)?;
    oracle::checkpoint(&recovered, expected, "recovered")?;
    if recovered != original {
        return Err("recovery appended to fenced queued custody".into());
    }
    drop(handler);
    oracle::verify(&recovered, expected)?;
    // A further reopen is idempotent: no second append, no reclassification.
    let again = fx.handler()?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    if std::fs::read(&fx.wal)? != recovered {
        return Err("second reopen appended to recovered custody".into());
    }
    drop(again);
    Ok(())
}

fn signed_patch(hub: &str, target: &str, expected: &Value) -> Result<(Vec<u8>, String), Error> {
    // Code bytes (incl. the qualified counter) were assembled by the Python generator.
    let mut files = BTreeMap::new();
    for (path, bytes) in expected["code_files"].as_object().ok_or("code_files")? {
        files.insert(path.clone(), bytes.as_str().ok_or("hex")?.to_owned());
    }
    let revision = code_tree_hash(&files)?;
    if revision != expected["code_revision"] {
        return Err("Rust and Python code tree hashes differ".into());
    }
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let generation = expected["generation"].as_u64().ok_or("generation")?;
    let mut value = json!({"revision":revision,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    let parsed = Patch::from_value(value.clone())?;
    let hub_key = SecretKey::from_bytes(&[2; 32]);
    value["signature"] = json!(hex::encode(
        hub_key.sign(&parsed.preimage(hub, target)?).to_bytes()
    ));
    Ok((wire::encode(&value)?, revision))
}

async fn transfer(
    connection: &iroh::endpoint::Connection,
    request: Value,
    data: &[u8],
) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    let mut sent = 0usize;
    let id = request["correlation_id"].clone();
    loop {
        let frame =
            tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
        if frame["type"] == "credit" {
            let allow = frame["bytes"].as_u64().ok_or("credit")? as usize;
            while sent < allow.min(data.len()) {
                let end = (sent + 32768).min(allow).min(data.len());
                wire::write_frame(
                    &mut send,
                    &json!({"type":"chunk","correlation_id":id,"offset":sent,"hex":hex::encode(&data[sent..end])}),
                )
                .await?;
                sent = end;
            }
            if sent == data.len() {
                wire::write_frame(&mut send, &json!({"type":"end","correlation_id":id})).await?;
                send.finish()?;
            }
            continue;
        }
        let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
        if eof.is_some() {
            return Err("trailing patch bytes".into());
        }
        return Ok(frame);
    }
}

async fn unary(connection: &iroh::endpoint::Connection, request: Value) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    send.finish()?;
    let reply =
        tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
    let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
    if eof.is_some() {
        return Err("trailing unary bytes".into());
    }
    Ok(reply)
}
