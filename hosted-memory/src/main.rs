//! Linux trusted-local hosted Session composition. No private Work/provider export.
//! Config is operator provisioned; the wire never supplies a Witness or path.
mod service_state;
use anyhow::{Result, anyhow, ensure};
use coglet_hub::{
    Store,
    memory_boundary::{AccessGrant, Purpose, Record, SessionHead, SourceBinding, Witness},
};
use coglet_memory::index::{Index, IndexedRecord, Origin, Provenance};
use coglet_memory_runner::{
    ActorWriteInput, ContinuationRequest, LocalWriteInput, QueryPlan,
    session::{ProtectedRoot, Session},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use coglet_runtime::digest;
use iroh::SecretKey;
use serde_json::{Value, json};
use service_state::{present, recovery_blocked};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const MAX_FRAME: usize = 65536;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs()
}
fn load(p: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(p)?)?)
}
fn private_new(p: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(p)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    File::open(p.parent().unwrap())?.sync_all()?;
    Ok(())
}
fn protected(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    ensure!(
        m.is_dir()
            && m.mode() & 0o777 == 0o700
            && m.uid() == unsafe { libc::geteuid() }
            && p.canonicalize()? == p,
        "unprotected directory"
    );
    Ok(())
}
fn string<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .ok_or_else(|| anyhow!("missing configured field"))
}
fn witness(c: &Value) -> Result<Witness> {
    Ok(Witness {
        hub: string(c, "hub")?.parse()?,
        device: string(c, "device")?.parse()?,
        target: string(c, "target")?.into(),
        scope: Scope {
            actor: string(c, "actor")?.into(),
            ticket: None,
        },
        grant: serde_json::from_value(c["grant"].clone())?,
        delegation_generation: 1,
    })
}
fn template(package: &Path) -> Result<Value> {
    Ok(
        json!({"manifest":load(&package.join("manifest.json"))?,"initial_files":{
 "/code/bin/step.wasm":hex::encode(fs::read(package.join("step.wasm"))?),
 "/code/build/provenance.cbor":hex::encode(fs::read(package.join("provenance.cbor"))?)}}),
    )
}
fn records(seed: &Path) -> Result<Vec<IndexedRecord>> {
    Ok(serde_json::from_value(load(seed)?["records"].clone())?)
}
fn source(r: &IndexedRecord, target: &str) -> SourceBinding {
    SourceBinding {
        source: r.provenance.source_id.clone(),
        target: target.into(),
        owner: r.provenance.owner_principal.clone(),
        scope: r.provenance.scope.clone(),
        generation: r.provenance.source_generation,
    }
}
fn head(c: &Value) -> Result<SessionHead> {
    Ok(SessionHead {
        epoch: c["epoch"].as_u64().ok_or_else(|| anyhow!("head absent"))?,
        pin: serde_json::from_value(c["pin"].clone())?,
    })
}
fn save_head(root: &Path, h: &SessionHead) -> Result<()> {
    let pending = root.join("head.next");
    private_new(
        &pending,
        &serde_json::to_vec(&json!({"epoch":h.epoch,"pin":h.pin}))?,
    )?;
    fs::rename(pending, root.join("head.json"))?;
    File::open(root)?.sync_all()?;
    Ok(())
}
// Permanent lock shared by the listener and offline recovery. Never unlink it.
fn service_lock(root: &Path) -> Result<File> {
    protected(root)?;
    let lease = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(root.join(".service.lock"))?;
    let m = lease.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o777 == 0o600,
        "unprotected service lock"
    );
    lease.try_lock()?;
    File::open(root)?.sync_all()?;
    Ok(lease)
}
fn private_json(path: &Path, limit: u64) -> Result<Value> {
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o777 == 0o600
            && m.len() <= limit,
        "unprotected input"
    );
    let mut bytes = Vec::new();
    Read::by_ref(&mut f)
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "input bound");
    Ok(serde_json::from_slice(&bytes)?)
}
fn recovery_fence(h: SessionHead) -> coglet_hub::memory_boundary::SessionRequest {
    coglet_hub::memory_boundary::SessionRequest {
        id: hex::encode(&SecretKey::generate().to_bytes()[..16]),
        deadline_unix_s: now() + 60,
        head: h,
        additions: vec![],
    }
}
fn recover_aborted(root: &Path, epoch: u64, reservation: &Path) -> Result<()> {
    let _lease = service_lock(root)?;
    ensure!(
        !recovery_blocked(root),
        "partial recovery requires inspection"
    );
    let c = private_json(&root.join("config.json"), 65536)?;
    ensure!(
        c["uid"] == unsafe { libc::geteuid() } && Path::new(string(&c, "root")?) == root,
        "configured owner/root mismatch"
    );
    let w = witness(&c)?;
    // Config and parents are authenticated operator-owned local deployment state.
    // No caller-supplied identity, guest, authority, clock or runtime setup.
    let protected = unsafe { ProtectedRoot::open(root)? };
    let old = if present(&root.join("head.json")) {
        Some(head(&private_json(&root.join("head.json"), 65536)?)?)
    } else {
        None
    };
    ensure!(
        old.as_ref()
            .map_or(epoch == 0, |h| h.epoch.checked_add(1) == Some(epoch)),
        "service predecessor mismatch"
    );
    let pin = serde_json::from_value(private_json(reservation, 65536)?)?;
    let fence = recovery_fence(SessionHead { epoch, pin });
    let archive = root.join(format!("refused-aborted-{epoch:04}.json"));
    let completed = root.join(format!("recovery-aborted-{epoch:04}.json"));
    ensure!(
        !present(&archive) && !present(&completed),
        "occupied recovery archive"
    );
    ensure!(
        present(&root.join("refused.json")),
        "refusal marker required"
    );
    // Authenticate/classify marker before mutation; its exact bytes are archived.
    let marker = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join("refused.json"))?;
    let m = marker.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o777 == 0o600,
        "unprotected refusal marker"
    );
    // Durable BEFORE the Store transaction. Every later failure/crash leaves this
    // guard closed, including Store-terminal/head-old and head-new/marker-old.
    private_new(
        &root.join("recovery.pending.json"),
        &serde_json::to_vec(&json!({
            "version":1,"epoch":epoch,"recovery_id":fence.id,
            "reservation":fence.head.pin,"previous_head":old.as_ref().map(|h|json!({"epoch":h.epoch,"pin":h.pin}))
        }))?,
    )?;
    let mut store = Store::open(string(&c, "store")?)?;
    // The service's previous durable pin must match the verified Store history,
    // not just its epoch number. Session separately verifies every historical WAL.
    let history = store.memory_session_abort_history(&w, &fence, || Some(now()))?;
    if let Some(previous) = &old {
        let retained = history
            .get(
                history
                    .len()
                    .checked_sub(2)
                    .ok_or_else(|| anyhow!("missing predecessor"))?,
            )
            .ok_or_else(|| anyhow!("missing predecessor"))?;
        ensure!(
            retained.session().epoch == previous.epoch && retained.final_pin() == &previous.pin,
            "service predecessor pin mismatch"
        );
    }
    drop(history);
    let (session, terminal) = Session::open(store, protected, string(&c, "guest")?)
        .recover_aborted(&w, &fence, || Some(now()))?;
    ensure!(
        terminal.epoch == epoch && terminal.pin.configuration == fence.head.pin.configuration,
        "terminal identity mismatch"
    );
    // Independent Store read verifies terminal chain/current authority before
    // publishing the service head; only Session verifies the read-only WALs.
    let mut check = Store::open(string(&c, "store")?)?;
    check.memory_session_check(&w, &recovery_fence(terminal.clone()), Some(now()))?;
    save_head(root, &terminal)?;
    ensure!(
        head(&private_json(&root.join("head.json"), 65536)?)? == terminal,
        "durable head mismatch"
    );
    // Semantic recovery and durable head precede moving (never deleting) refusal.
    fs::rename(root.join("refused.json"), &archive)?;
    File::open(root)?.sync_all()?;
    let archived = fs::symlink_metadata(&archive)?;
    ensure!(
        archived.ino() == m.ino() && archived.dev() == m.dev(),
        "refusal archive mismatch"
    );
    fs::rename(root.join("recovery.pending.json"), completed)?;
    File::open(root)?.sync_all()?;
    drop(session); // keep ProtectedRoot held until all service metadata is durable
    println!(
        "{}",
        json!({"recovered_aborted":true,"epoch":terminal.epoch,"pin":terminal.pin,"committed":false})
    );
    Ok(())
}
fn init(root: &Path, db: &Path, package: &Path, seed: &Path) -> Result<()> {
    protected(root)?;
    ensure!(
        !root.join("config.json").exists() && !root.join("provisioning.json").exists(),
        "already provisioned or incomplete; never rekey"
    );
    let initial_template = template(package)?;
    let initial_records = records(seed)?;
    ensure!(
        !initial_records.is_empty()
            && initial_records
                .iter()
                .all(|r| r.provenance.origin == Origin::Imported
                    && r.provenance.source_id != "local:daveey:m1b"),
        "import provenance refused"
    );
    Index::build(1, initial_records.clone()).map_err(|_| anyhow!("corpus refused"))?;
    let owner = SecretKey::generate();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let target = format!("coglet:{}", owner.public());
    private_new(&root.join("owner.key"), &owner.to_bytes())?;
    private_new(
        &root.join("provisioning.json"),
        &serde_json::to_vec(
            &json!({"target":target,"hub":hub.to_string(),"device":device.to_string(),"state":"begun; no automatic recovery"}),
        )?,
    )?;
    // Init is a trusted local admin invocation, never available over the socket.
    let a = Authority::open(db)?;
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(target.clone()),
        generation: 1,
        expires: now() + 86400 * 30,
    };
    a.open_window(Duration::from_secs(30))?;
    let invite = a.issue_invite(hub, Duration::from_secs(30), vec![grant.clone()])?;
    a.enroll(hub, Some(&invite))?;
    a.close_window()?;
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    a.provision_scope(hub, &scope, &grant)?;
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":1,"expires":grant.expires,"methods":["hub.inbox"]});
    let signature = owner.sign(&signing::preimage("delegation", &statement)?);
    a.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(now()))?;
    let mut setup = initial_template;
    setup["manifest"]["id"] = json!(target);
    let wasm = hex::decode(string(&setup["initial_files"], "/code/bin/step.wasm")?)?;
    private_new(&root.join("template.json"), &serde_json::to_vec(&setup)?)?;
    let local = SourceBinding {
        source: "local:daveey:m1b".into(),
        target: target.clone(),
        owner: "daveey".into(),
        scope: "m1b-local".into(),
        generation: 1,
    };
    let c = json!({"store":db,"root":root,"target":target,"hub":hub.to_string(),"device":device.to_string(),"actor":scope.actor,"grant":grant,"guest":digest(&wasm),"uid":unsafe{libc::geteuid()},"local_source":local,"expires":grant.expires});
    let w = witness(&c)?;
    let mut store = Store::open(db)?;
    let rs = initial_records;
    ensure!(!rs.is_empty(), "empty corpus");
    let mut sources = Vec::new();
    for r in &rs {
        let s = source(r, &w.target);
        if !sources.contains(&s) {
            sources.push(s);
        }
    }
    for s in sources.iter().chain(std::iter::once(&local)) {
        store.memory_bind_source(s)?;
        store.memory_provision_grant(
            &AccessGrant {
                source: s.clone(),
                actor: scope.actor.clone(),
                purpose: Purpose::Query,
                generation: 1,
                expires_unix_s: grant.expires,
            },
            Some(now()),
        )?;
    }
    store.memory_provision_grant(
        &AccessGrant {
            source: local.clone(),
            actor: scope.actor.clone(),
            purpose: Purpose::Write,
            generation: 1,
            expires_unix_s: grant.expires,
        },
        Some(now()),
    )?;
    store.memory_append_dependencies(&w, &Purpose::Query, &sources, Some(now()))?;
    for r in &rs {
        store.memory_retain_record(
            &w,
            &Purpose::Query,
            &Record {
                id: r.id.clone(),
                revision: r.revision,
                source: source(r, &w.target),
                text_digest: digest(r.text.as_bytes()),
            },
            Some(now()),
        )?;
    }
    private_new(
        &root.join("seed.json"),
        &serde_json::to_vec(&json!({"version":1,"records":rs}))?,
    )?;
    private_new(&root.join("config.json"), &serde_json::to_vec(&c)?)?;
    println!(
        "{}",
        json!({"provisioned":true,"target":target,"records":rs.len(),"private_export":false})
    );
    Ok(())
}
fn grant_local_writes(root: &Path) -> Result<()> {
    protected(root)?;
    let c = load(&root.join("config.json"))?;
    let w = witness(&c)?;
    let rs = records(&root.join("seed.json"))?;
    let local: SourceBinding = serde_json::from_value(c["local_source"].clone())?;
    ensure!(
        local.target == w.target
            && rs.iter().all(|r| r.provenance.origin == Origin::Imported
                && r.provenance.source_id != local.source),
        "source separation refused"
    );
    let mut store = Store::open(string(&c, "store")?)?;
    let mut sources = vec![local];
    for r in &rs {
        let s = source(r, &w.target);
        if !sources.contains(&s) {
            sources.push(s);
        }
    }
    // Explicit local admin policy: whole-union Write is required by landed Store
    // semantics. The socket never accepts imported source provenance or Git writes.
    for s in &sources {
        store.memory_provision_grant(
            &AccessGrant {
                source: s.clone(),
                actor: w.scope.actor.clone(),
                purpose: Purpose::Write,
                generation: 1,
                expires_unix_s: c["expires"].as_u64().ok_or_else(|| anyhow!("expiry"))?,
            },
            Some(now()),
        )?;
    }
    println!(
        "{}",
        json!({"union_write_sources":sources.len(),"actual_write_source":c["local_source"]["source"],"upstream_push":false})
    );
    Ok(())
}
fn writes(req: &Value, c: &Value) -> Result<Vec<ActorWriteInput>> {
    let Some(v) = req.get("write") else {
        return Ok(vec![]);
    };
    let s: SourceBinding = serde_json::from_value(c["local_source"].clone())?;
    let revision = v["revision"].as_u64().unwrap_or(1);
    let expected = if revision == 1 {
        None
    } else {
        Some(revision - 1)
    };
    Ok(vec![ActorWriteInput {
        write: LocalWriteInput {
            id: string(v, "operation")?.into(),
            expected_revision: expected,
            record: IndexedRecord {
                id: string(v, "id")?.into(),
                text: string(v, "text")?.into(),
                revision,
                provenance: Provenance {
                    origin: Origin::Local,
                    source_id: s.source,
                    source_generation: s.generation,
                    owner_principal: s.owner,
                    scope: s.scope,
                },
            },
        },
        grant_generation: 1,
    }])
}
fn execute(c: &Value, req: &Value) -> Result<Value> {
    let root = PathBuf::from(string(c, "root")?);
    protected(&root)?;
    let w = witness(c)?;
    let protected = unsafe { ProtectedRoot::open(&root)? };
    let store = Store::open(string(c, "store")?)?;
    let id = string(req, "id")?;
    let query = string(req, "query")?;
    let expiry = now() + 60;
    let writes = writes(req, c)?;
    let (_, output, h) = if root.join("head.json").exists() {
        Session::open(store, protected, string(c, "guest")?).advance_with_write_budget(
            &w,
            head(&load(&root.join("head.json"))?)?,
            ContinuationRequest {
                id: id.into(),
                deadline_unix_s: expiry,
                query: query.into(),
                limit: 8,
                writes,
            },
            || Some(now()),
        )?
    } else {
        let setup = load(&root.join("template.json"))?;
        let index = Index::build(1, records(&root.join("seed.json"))?)
            .map_err(|_| anyhow!("corpus refused"))?;
        let plan = QueryPlan::prepare_actor(
            &setup,
            &index,
            id,
            expiry,
            query,
            8,
            string(c, "guest")?,
            writes,
        )?
        .with_representative_write_budget()?;
        Session::create(store, protected, &w, plan, || Some(now()))?
    };
    save_head(&root, &h)?;
    // Local-only plaintext is returned solely to this authenticated same-UID client.
    Ok(
        json!({"ok":true,"epoch":h.epoch,"records":output.iter().map(|r|json!({"id":r.id,"revision":r.revision,"text":r.text})).collect::<Vec<_>>()}),
    )
}
fn frame(s: &mut UnixStream) -> Result<Value> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut b = [0; 4];
    s.read_exact(&mut b)?;
    let n = u32::from_be_bytes(b) as usize;
    ensure!(n <= MAX_FRAME, "frame bound");
    let mut b = vec![0; n];
    s.read_exact(&mut b)?;
    Ok(serde_json::from_slice(&b)?)
}
fn reply(s: &mut UnixStream, v: &Value) -> Result<()> {
    let b = serde_json::to_vec(v)?;
    // Eight 2048-byte texts + 128-byte IDs can expand sixfold in JSON.
    ensure!(b.len() <= 131072, "reply bound");
    s.write_all(&(b.len() as u32).to_be_bytes())?;
    s.write_all(&b)?;
    Ok(())
}
#[cfg(target_os = "linux")]
fn uid(s: &UnixStream) -> Result<u32> {
    let mut cr: libc::ucred = unsafe { std::mem::zeroed() };
    let mut n = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    ensure!(
        unsafe {
            libc::getsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cr as *mut _ as *mut _,
                &mut n,
            )
        } == 0,
        "peer credentials"
    );
    Ok(cr.uid)
}
#[cfg(not(target_os = "linux"))]
fn uid(_s: &UnixStream) -> Result<u32> {
    Err(anyhow!("Linux SO_PEERCRED required"))
}
fn health_ready(root: &Path, c: &Value) -> bool {
    if recovery_blocked(root) || present(&root.join("refused.json")) {
        return false;
    }
    if !root.join("head.json").exists() {
        return !root.join("begun.json").exists();
    }
    let check = || -> Result<()> {
        let w = witness(c)?;
        let h = head(&load(&root.join("head.json"))?)?;
        let mut store = Store::open(string(c, "store")?)?;
        store.memory_session_check(
            &w,
            &coglet_hub::memory_boundary::SessionRequest {
                id: hex::encode(&SecretKey::generate().to_bytes()[..16]),
                deadline_unix_s: now() + 10,
                head: h,
                additions: vec![],
            },
            Some(now()),
        )?;
        Ok(())
    };
    check().is_ok()
}
fn serve(root: &Path) -> Result<()> {
    protected(root)?;
    let c = load(&root.join("config.json"))?;
    ensure!(
        c["uid"] == unsafe { libc::geteuid() },
        "configured owner mismatch"
    );
    let _lease = service_lock(root)?;
    let sock = root.join("control.sock");
    if sock.exists() {
        use std::os::unix::fs::FileTypeExt;
        let m = fs::symlink_metadata(&sock)?;
        ensure!(
            m.file_type().is_socket() && m.uid() == unsafe { libc::geteuid() },
            "foreign socket"
        );
        ensure!(
            UnixStream::connect(&sock)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused),
            "listener alive or ambiguous"
        );
        fs::remove_file(&sock)?;
    }
    let listener = UnixListener::bind(&sock)?;
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600))?;
    for incoming in listener.incoming() {
        let mut s = incoming?;
        if uid(&s)? != unsafe { libc::geteuid() } {
            continue;
        }
        let req = match frame(&mut s) {
            Ok(v) => v,
            Err(_) => {
                let _ = reply(&mut s, &json!({"ok":false,"code":"invalid_frame"}));
                continue;
            }
        };
        if req["method"] == "health" {
            let ready = health_ready(root, &c);
            let _ = reply(
                &mut s,
                &json!({"ok":ready,"local_only":true,"native_readiness":"not_attested","target":c["target"],"head":if root.join("head.json").exists(){load(&root.join("head.json"))?["epoch"].clone()}else{Value::Null}}),
            );
            continue;
        }
        if req["method"] != "query" {
            let _ = reply(&mut s, &json!({"ok":false,"code":"unsupported_method"}));
            continue;
        }
        if recovery_blocked(root) || present(&root.join("refused.json")) {
            let _ = reply(
                &mut s,
                &json!({"ok":false,"code":"operator_inspection_required","retry":false}),
            );
            continue;
        }
        let valid_id = |s: &str| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !req["id"].as_str().is_some_and(valid_id)
            || !req["query"].as_str().is_some_and(|s| s.len() <= 4096)
        {
            let _ = reply(&mut s, &json!({"ok":false,"code":"invalid_argument"}));
            continue;
        }
        if let Some(v) = req.get("write")
            && (!v["operation"].as_str().is_some_and(valid_id)
                || !v["id"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 128)
                || !v["text"].as_str().is_some_and(|s| s.len() <= 2048)
                || v.get("revision")
                    .is_some_and(|v| v.as_u64().is_none_or(|n| n == 0)))
        {
            let _ = reply(&mut s, &json!({"ok":false,"code":"invalid_argument"}));
            continue;
        }
        if !root.join("head.json").exists() {
            private_new(
                &root.join("begun.json"),
                b"initial request entered; retained on failure",
            )?;
        }
        match execute(&c, &req) {
            Ok(v) => {
                let _ = reply(&mut s, &v);
            }
            Err(e) => {
                let _ = private_new(
                    &root.join("refused.json"),
                    b"session refused; operator inspection required",
                );
                let code = match e.to_string().as_str() {
                    "permission_denied" => "permission_denied",
                    "runtime custody mismatch" => "runtime_custody_mismatch",
                    "historical runtime refused" => "historical_runtime_refused",
                    _ => "session_refused",
                };
                let _ = reply(&mut s, &json!({"ok":false,"code":code,"retry":false}));
                return Err(anyhow!(
                    "session refused; retained custody requires operator inspection"
                ));
            }
        }
    }
    Ok(())
}
fn run() -> Result<()> {
    let a: Vec<_> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("inspect-custody") if a.len() == 3 => {
            let root = Path::new(&a[2]);
            protected(root)?;
            let c = load(&root.join("config.json"))?;
            let target = string(&c, "target")?;
            for epoch in 0..=32 {
                let wal = root.join(format!(
                    "memory-{}-{epoch:04}.wal",
                    digest(target.as_bytes())
                ));
                if !wal.exists() {
                    break;
                }
                let store = coglet_runtime::DurableStore::open_completed(&wal)
                    .map_err(|_| anyhow!("read-only WAL refused"))?;
                for record in store.records() {
                    let failure = record["failure"]["kind"]
                        .as_str()
                        .filter(|s| {
                            [
                                "compute",
                                "wall",
                                "memory",
                                "trap",
                                "host_bytes",
                                "invalid",
                                "host",
                            ]
                            .contains(s)
                        })
                        .unwrap_or("other_or_none");
                    println!(
                        "{}",
                        json!({"epoch":epoch,"status":if record["status"]=="committed"{"committed"}else{"not_committed"},"failure":failure,"usage":record["usage"]})
                    );
                }
            }
            Ok(())
        }
        Some("source-hash") if a.len() == 3 => {
            let files: std::collections::BTreeMap<String, String> =
                serde_json::from_slice(&fs::read(&a[2])?)?;
            println!("{}", coglet_proto::manage_patch::code_tree_hash(&files)?);
            Ok(())
        }
        Some("init") if a.len() == 6 => init(
            Path::new(&a[2]),
            Path::new(&a[3]),
            Path::new(&a[4]),
            Path::new(&a[5]),
        ),
        Some("grant-local-writes") if a.len() == 3 => grant_local_writes(Path::new(&a[2])),
        Some("serve") if a.len() == 3 => serve(Path::new(&a[2])),
        Some("recover-aborted") if a.len() == 5 => {
            recover_aborted(Path::new(&a[2]), a[3].parse()?, Path::new(&a[4]))
        }
        _ => Err(anyhow!(
            "usage: hosted-memory init ROOT STORE PACKAGE SEED | serve ROOT | recover-aborted ROOT EPOCH RESERVATION_JSON"
        )),
    }
}
fn main() {
    if run().is_err() {
        eprintln!("hosted memory refused (details withheld)");
        std::process::exit(1);
    }
}
