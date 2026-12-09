//! Explicit local operator installation. Never enrolls a peer, creates an
//! identity, widens a scope, or supplies execution/provider disclosure consent.
use super::*;
use crate::{Kernel, Registration};
use coglet_proto::transport::{ALPN, Role, Session};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::json;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    runtime: PathBuf,
    /// Independently reviewed qualified bytes; compiling is not self-approval.
    wasm_sha256: String,
    registration: Registration,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provision {
    host_config: PathBuf,
    hub_key: PathBuf,
    device_key: PathBuf,
    members: [Member; 2],
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let f = protected_file(path)?;
    let mut bytes = Vec::new();
    f.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| denied())?;
    if bytes.len() as u64 > limit {
        return Err(denied());
    }
    Ok(bytes)
}
fn key(path: &Path) -> Result<SecretKey> {
    let raw = read(path, 256)?;
    let bytes = if raw.len() == 32 {
        raw
    } else {
        hex::decode(std::str::from_utf8(&raw).map_err(|_| denied())?.trim())
            .map_err(|_| denied())?
    };
    Ok(SecretKey::from_bytes(
        &bytes.try_into().map_err(|_| denied())?,
    ))
}
fn tree(runtime: &[u8], target: &str) -> Result<BTreeMap<String, String>> {
    let r: Value = serde_json::from_slice(runtime).map_err(|_| denied())?;
    if r["setup"]["manifest"]["id"] != target {
        return Err(denied());
    }
    let mut files = BTreeMap::new();
    for (path, value) in r["setup"]["initial_files"].as_object().ok_or_else(denied)? {
        let path = path.strip_prefix("/code/").ok_or_else(denied)?;
        let bytes = value.as_str().ok_or_else(denied)?;
        hex::decode(bytes).map_err(|_| denied())?;
        files.insert(path.to_owned(), bytes.to_owned());
    }
    files.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&r["setup"]["manifest"]).map_err(|_| denied())?),
    );
    // Admission verifies the real signed provenance and qualified guest. Never
    // promote the old unsigned preparation's v0.1 record by relabelling it.
    let provenance = hex::decode(files.get("build/provenance.cbor").ok_or_else(denied)?)
        .map_err(|_| denied())?;
    let p = coglet_proto::wire::decode(&provenance).map_err(|_| denied())?;
    if p["version"] != "2.0"
        || coglet_runtime::validate("hub-build-record", &p).is_err()
        || p["rewritten_sha256"]
            != hex::encode(Sha256::digest(
                hex::decode(files.get("bin/step.wasm").ok_or_else(denied)?)
                    .map_err(|_| denied())?,
            ))
    {
        return Err(denied());
    }
    coglet_proto::manage_patch::code_tree_hash(&files).map_err(|_| denied())?;
    Ok(files)
}
fn pair_member(files: &BTreeMap<String, String>, c: &Config, consumer: bool) -> Result<()> {
    let decode = |name: &str| -> Result<Value> {
        serde_json::from_slice(
            &hex::decode(files.get(name).ok_or_else(denied)?).map_err(|_| denied())?,
        )
        .map_err(|_| denied())
    };
    let manifest = decode("manifest.json")?;
    coglet_runtime::validate("manifest", &manifest).map_err(|_| denied())?;
    let binding = serde_json::to_value(&c.binding).map_err(|_| denied())?;
    if consumer {
        let config = decode("browser-work/config.json")?;
        let wasm =
            hex::decode(files.get("bin/step.wasm").ok_or_else(denied)?).map_err(|_| denied())?;
        if config["binding"] != binding
            || config["owner"] != c.origin.target
            || hex::encode(Sha256::digest(wasm)) != c.binding.wasm_sha256
        {
            return Err(denied());
        }
    } else {
        let config = decode("face/work.json")?;
        if config["browser"] != binding
            || config["executor"] != c.executor.target
            || config["catalog_sha256"] != c.binding.intent_catalog_sha256
            || decode("face/identity.json")?["coglet"] != c.origin.target
        {
            return Err(denied());
        }
    }
    Ok(())
}
fn request(intent: &[u8], w: &WitnessFile, method: &str, params: Value) -> Value {
    // Identical immutable provisioning intent retries the ORIGINAL operation.
    // This is a deduplication ID, never an identity or authorization witness.
    let mut hash = Sha256::new();
    hash.update(b"coglet.compiled-pair.provision.v1\0");
    hash.update(intent);
    hash.update(serde_json::to_vec(&json!([w.target, method, params])).expect("JSON value"));
    let id = hex::encode(&hash.finalize()[..16]);
    let mut context = json!({"actor":w.actor});
    if let Some(t) = &w.ticket {
        context["ticket"] = json!(t);
    }
    json!({"method":method,"target":w.target,"correlation_id":id,
        "timeout_ms":30000,"params":params,"context":context})
}
fn applied(reply: Value) -> Result<Value> {
    if reply["type"] != "reply"
        || reply["result"]["state"] != "applied"
        || !reply["result"]["error"].is_null()
    {
        return Err(denied());
    }
    Ok(reply["result"].clone())
}
/// Install under the same existing root lock as the finite installed owner.
/// A partial failure retains original signed WALs/receipts; never deletes them.
pub fn run(path: &Path) -> Result<()> {
    let bytes = read(path, CONFIG_LIMIT)?;
    if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
        return Err(denied());
    }
    let p: Provision = serde_json::from_slice(&bytes).map_err(|_| denied())?;
    let config_bytes = read(&p.host_config, CONFIG_LIMIT)?;
    let c = Config::parse(&config_bytes)?;
    let mut intent = Sha256::new();
    intent.update(&bytes);
    intent.update(&config_bytes);
    let hub_key = key(&p.hub_key)?;
    let device_key = key(&p.device_key)?;
    if hub_key.public().to_string() != c.device.hub
        || device_key.public().to_string() != c.device.device
    {
        return Err(denied());
    }
    let _lock = StateLock::acquire(&c.hub_root).map_err(|_| denied())?;
    let db = c.hub_root.join("kernel.db");
    // No fresh enrollment or replacement authority database as a side effect.
    let _existing = protected_database(&db)?;
    if fs::canonicalize(&c.authority_path).map_err(|_| denied())?
        != fs::canonicalize(&db).map_err(|_| denied())?
    {
        return Err(denied());
    }
    let mut patches = Vec::new();
    for (member, witness) in p.members.iter().zip([&c.origin, &c.executor]) {
        if member.registration.coglet != witness.target
            || member.registration.device != c.device.device
        {
            return Err(denied());
        }
        let runtime = read(&member.runtime, 16_777_216)?;
        intent.update(&runtime);
        let files = tree(&runtime, &witness.target)?;
        pair_member(&files, &c, witness.target == c.executor.target)?;
        let wasm =
            hex::decode(files.get("bin/step.wasm").ok_or_else(denied)?).map_err(|_| denied())?;
        if !coglet_types_current::browser_work::hex(&member.wasm_sha256, 64)
            || member.wasm_sha256 != hex::encode(Sha256::digest(wasm))
        {
            return Err(denied());
        }
        let (patch, bytes) = crate::build::sign_patch(&hub_key, &witness.target, &files, 1, None)
            .map_err(|_| denied())?;
        patches.push((patch.value()["revision"].clone(), bytes));
    }
    let intent = intent.finalize();
    tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|_| denied())?.block_on(async move {
        let hub = hub_key.public();
        let device = device_key.public();
        let kernel = Kernel::open(&c.hub_root, hub, Arc::new(unix_now)).map_err(|_| denied())?;
        let authority = Authority::open(&db).map_err(|_| denied())?;
        let handler = DeviceHandler::new_with_browser_original_adapters(DeviceConfig {
            hub, device, wal_root:c.device.wal_root, quarantine:c.device.quarantine,
            catalog:c.device.catalog, grants:c.device.grants, kill_switch:c.device.kill_switch,
            targets:c.device.targets, adapter:None, profile:None,
        }, authority, &c.validator_path, Arc::new(unix_now), c.device.adapters, c.binding.clone(), c.origin.target.clone()).map_err(|_| denied())?;
        for m in &p.members { kernel.register(m.registration.clone()).await.map_err(|_| denied())?; }
        // Actual authenticated transport using the EXISTING key pair. Normal
        // hub.enroll resumes an existing enrollment; no invite/window is issued.
        let h = Endpoint::builder(presets::Minimal).secret_key(hub_key).alpns(vec![ALPN.to_vec()]).bind().await.map_err(|_| denied())?;
        let d = Endpoint::builder(presets::Minimal).secret_key(device_key).bind().await.map_err(|_| denied())?;
        let connect = d.connect(h.addr(), ALPN);
        let accept = async { h.accept().await.ok_or_else(denied)?.await.map_err(|_| denied()) };
        let (dc, hc) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::try_join!(async {connect.await.map_err(|_| denied())}, accept)
        }).await.map_err(|_| denied())??;
        let ds = Session::new(dc, device, Role::Device).map_err(|_| denied())?;
        let hs = Session::new(hc, hub, Role::Hub).map_err(|_| denied())?;
        let server = tokio::spawn(hs.clone().serve(Arc::new(kernel)));
        let enrollment = ds.request(json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
            "correlation_id":hex::encode(&SecretKey::generate().to_bytes()[..16]),"params":{"offer":{"versions":["2.0"]},"invite":null}})).await.map_err(|_| denied())?;
        if enrollment["type"] != "reply" { server.abort(); return Err(denied()); }
        let device_server = tokio::spawn(ds.serve(Arc::new(handler.clone())));
        let outcome = async {
            let mut receipts = Vec::new();
            for ((m,w),(revision,bytes)) in p.members.iter().zip([&c.origin,&c.executor]).zip(&patches) {
                let staged = hs.patch(request(&intent,w,"manage.patch",json!({"size":bytes.len(),"sha256":hex::encode(Sha256::digest(bytes))})),&mut bytes.as_slice()).await.map_err(|_| denied())?;
                receipts.push(applied(staged)?);
                receipts.push(applied(hs.request(request(&intent,w,"hub.install",json!({"initial":revision,"delegation":m.registration.delegation}))).await.map_err(|_| denied())?)?);
            }
            applied(hs.request(request(&intent,&c.origin,"hub.start",json!({}))).await.map_err(|_| denied())?)?;
            let origin = handler.share_service(&c.origin.target).ok_or_else(denied)?;
            origin.lock().map_err(|_| denied())?.supervised_now().map_err(|_| denied())?;
            handler.select_browser_clock_origin(&c.origin.target,&c.binding).await.map_err(|_| denied())?;
            applied(hs.request(request(&intent,&c.executor,"hub.start",json!({}))).await.map_err(|_| denied())?)?;
            handler.verify_browser_clock_origin(&c.origin.target,&c.binding).await.map_err(|_| denied())?;
            let registration = handler.authenticate_browser_registration(&c.binding).await.map_err(|_| denied())?;
            let source = handler.share_service(&c.origin.target).ok_or_else(denied)?;
            let logical = source.lock().map_err(|_| denied())?.supervised_clock_observation().map_err(|_| denied())?.logical_us();
            let mut store = Store::open(&db).map_err(|_| denied())?;
            store.work_browser_pin_local_pair(&c.household,&c.origin.witness(hub,device),&c.executor.witness(hub,device),&registration,
                &crate::work_router::WorkClock{unix_s:unix_now(),logical_us:Some(logical)}).map_err(|_| denied())?;
            println!("{}",json!({"installed":true,"binding":c.binding,"receipts":receipts,"execution_consent":false,"disclosure_consent":false}));
            Ok(())
        }.await;
        device_server.abort(); server.abort(); d.close().await; h.close().await;
        outcome
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn immutable_retry_ids_and_failed_receipts() {
        let witness = WitnessFile {
            target: "coglet:target".into(),
            actor: "hub:actor".into(),
            ticket: None,
            generation: 1,
            expires: 100,
            delegation_generation: 1,
        };
        let a = request(b"original", &witness, "hub.start", json!({}));
        assert_eq!(a, request(b"original", &witness, "hub.start", json!({})));
        assert_ne!(
            a["correlation_id"],
            request(b"replacement", &witness, "hub.start", json!({}))["correlation_id"]
        );
        assert_ne!(
            a["correlation_id"],
            request(b"original", &witness, "hub.install", json!({}))["correlation_id"]
        );
        assert!(
            applied(json!({"type":"reply", "result":{"state":"failed","error":null}})).is_err()
        );
        assert!(
            applied(json!({"type":"reply", "result":{"state":"applied","error":null}})).is_ok()
        );
    }
    #[test]
    fn existing_key_custody_never_creates_or_follows_aliases() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("identity");
        assert!(key(&p).is_err());
        assert!(!p.exists());
        fs::write(&p, hex::encode([7; 32])).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            key(&p).unwrap().public(),
            SecretKey::from_bytes(&[7; 32]).public()
        );
        let alias = d.path().join("alias");
        symlink(&p, &alias).unwrap();
        assert!(key(&alias).is_err());
        fs::remove_file(&alias).unwrap();
        fs::hard_link(&p, &alias).unwrap();
        assert!(key(&p).is_err());
    }
    #[test]
    fn tree_refuses_unsigned_preparation_and_signatures_bind_exact_target() {
        let target = format!("coglet:{}", SecretKey::from_bytes(&[8; 32]).public());
        let record = coglet_proto::wire::encode(&json!({"version":"0.1"})).unwrap();
        let mut r = json!({"setup":{"manifest":{"id":target},"initial_files":{
            "/code/bin/step.wasm":"0061736d01000000", "/code/build/provenance.cbor":hex::encode(record)}}});
        assert!(tree(&serde_json::to_vec(&r).unwrap(), &target).is_err());
        r["setup"]["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
            coglet_proto::wire::encode(&json!({"version":"2.0", "source_tree":"ab".repeat(32),
                "recipe_sha256":"cd".repeat(32), "policy_sha256":"ef".repeat(32),
                "transform_sha256":"12".repeat(32), "original_sha256":"34".repeat(32),
                "rewritten_sha256":hex::encode(Sha256::digest(hex::decode("0061736d01000000").unwrap()))})).unwrap()
        ));
        let files = tree(&serde_json::to_vec(&r).unwrap(), &target).unwrap();
        let key = SecretKey::from_bytes(&[9; 32]);
        let (p, bytes) = crate::build::sign_patch(&key, &target, &files, 1, None).unwrap();
        p.verify(&key.public().to_string(), &target).unwrap();
        assert!(
            p.verify(
                &key.public().to_string(),
                "coglet:0000000000000000000000000000000000000000000000000000000000000000"
            )
            .is_err()
        );
        assert_eq!(
            coglet_proto::manage_patch::Patch::decode(&bytes)
                .unwrap()
                .value(),
            p.value()
        );
        assert!(tree(&serde_json::to_vec(&r).unwrap(), "wrong").is_err());
        r["setup"]["initial_files"]["/code/bin/step.wasm"] = json!("0061736d0100000000");
        assert!(tree(&serde_json::to_vec(&r).unwrap(), &target).is_err());
    }
}
fn protected_database(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| denied())?;
    let m = f.metadata().map_err(|_| denied())?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
        return Err(denied());
    }
    Ok(f)
}
