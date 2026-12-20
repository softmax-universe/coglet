//! Actual mock receiver over encrypted iroh. Preinstall only: no guest, live
//! namespace, install or qualified H-build is claimed by these tests.
use coglet_mock::{
    hub::MockHub,
    manage::{MockPatchConfig, MockPatchReceiver},
};
use coglet_proto::{
    authority::{
        Authority, Grant, Scope,
        patches::{PatchOperation, PatchPins, PatchStore},
    },
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{Role, Session},
    wire,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::task::JoinHandle;

const NOW: u64 = 1_800_000_000;
#[path = "manage_preinstall/installed.rs"]
mod installed;
struct ServingTask(JoinHandle<()>);
impl Drop for ServingTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
struct Fixture {
    hub: MockHub,
    endpoint: Endpoint,
    session: Session,
    serving: ServingTask,
    device_session: Session,
    authority: Authority,
    config: MockPatchConfig,
    target: String,
    root: tempfile::TempDir,
}
impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let hub = MockHub::start().await.unwrap();
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::generate())
            .bind()
            .await
            .unwrap();
        let key = SecretKey::from_bytes(&[3; 32]);
        let target = format!("coglet:{}", key.public());
        let authority = Authority::open(root.path().join("authority.db")).unwrap();
        authority.open_window(Duration::from_secs(30)).unwrap();
        let grants: Vec<_> = ["manage.patch", "hub.receipt", "hub.install", "hub.status"]
            .into_iter()
            .map(|method| Grant {
                method: method.into(),
                target: Some(target.clone()),
                expires: NOW + 1000,
                generation: 7,
            })
            .collect();
        let invite = authority
            .issue_invite(hub.id(), Duration::from_secs(30), grants.clone())
            .unwrap();
        authority.enroll(hub.id(), Some(&invite)).unwrap();
        for actor in [
            format!("hub:{}", hub.id()),
            format!("hub:{}", SecretKey::from_bytes(&[9; 32]).public()),
        ] {
            for grant in &grants {
                authority
                    .provision_scope(
                        hub.id(),
                        &Scope {
                            actor: actor.clone(),
                            ticket: None,
                        },
                        grant,
                    )
                    .unwrap();
            }
        }
        let statement = json!({"purpose":"delegation", "hub":hub.id().to_string(),"device":endpoint.id().to_string(),"coglet":target,"generation":9,"expires":NOW+1000,"methods":["hub.install","hub.receipt","hub.status","manage.patch"]});
        let signed = json!({"signature":hex::encode(key.sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes()),"signer":key.public().to_string(),"statement":statement});
        authority
            .accept_delegation(hub.id(), endpoint.id(), &target, &signed, || Some(NOW))
            .unwrap();
        let config = MockPatchConfig {
            hub: hub.id(),
            device: endpoint.id(),
            quarantine: root.path().join("quarantine"),
            targets: BTreeMap::from([(target.clone(), (7, 9))]),
        };
        let invite = hub
            .invite(endpoint.id(), Duration::from_secs(30), vec![])
            .await
            .unwrap();
        // Negotiate through the real shared Kernel, never a canned enroll reply.
        let session_device = Session::new(
            endpoint
                .connect(hub.addr(), coglet_proto::transport::ALPN)
                .await
                .unwrap(),
            endpoint.id(),
            Role::Device,
        )
        .unwrap();
        let receiver =
            MockPatchReceiver::open(authority.clone(), config.clone(), Arc::new(|| Some(NOW)))
                .unwrap();
        let serve_session = session_device.clone();
        let serving = tokio::spawn(async move {
            let _ = serve_session.serve(Arc::new(receiver)).await;
        });
        let enrolled = session_device.request(json!({"correlation_id":"01".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":invite,"offer":{"versions":["2.0"]}},"timeout_ms":10000})).await.unwrap();
        assert_eq!(enrolled["result"]["selection"]["version"], "2.0");
        let session = hub.session(endpoint.id()).await.unwrap();
        Self {
            hub,
            endpoint,
            session,
            serving: ServingTask(serving),
            device_session: session_device,
            authority,
            config,
            target,
            root,
        }
    }
    fn files(&self) -> BTreeMap<String, String> {
        // Capability-free finite executable profile, not a native mock engine.
        let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
        let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),"original_sha256":hash(&wasm),"rewritten_sha256":hash(&wasm)});
        let manifest = json!({"version":"1.0","id":self.target,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":"fixture.interpreter","memory_pages":2,"wall_time_us":2000000,"max_events":16,"host_bytes":65536}});
        BTreeMap::from([
            ("bin/step.wasm".into(), hex::encode(wasm)),
            (
                "build/provenance.cbor".into(),
                hex::encode(wire::encode(&record).unwrap()),
            ),
            (
                "manifest.json".into(),
                hex::encode(serde_json::to_vec(&manifest).unwrap()),
            ),
            ("payload".into(), hex::encode(vec![8; 80000])),
        ])
    }
    fn patch(&self, files: &BTreeMap<String, String>, generation: u64) -> Value {
        let revision = code_tree_hash(files).unwrap();
        let changes: Vec<_> = files
            .iter()
            .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
            .collect();
        let mut value = json!({"revision":revision,"generation":generation,"files":changes,"signature":"00".repeat(64)});
        self.sign(&mut value);
        value
    }
    fn sign(&self, value: &mut Value) {
        let patch = Patch::from_value(value.clone()).unwrap();
        value["signature"] = json!(hex::encode(
            SecretKey::from_bytes(&[2; 32])
                .sign(
                    &patch
                        .preimage(&self.hub.id().to_string(), &self.target)
                        .unwrap()
                )
                .to_bytes()
        ));
    }
    fn request(&self, id: u8, bytes: &[u8]) -> Value {
        json!({"correlation_id":format!("{id:02x}").repeat(16),"method":"manage.patch","target":self.target,"params":{"size":bytes.len(),"sha256":hash(bytes)},"context":{"actor":format!("hub:{}",self.hub.id())},"timeout_ms":10000})
    }
    async fn send(&self, id: u8, value: &Value) -> (Value, Value) {
        let bytes = wire::encode(value).unwrap();
        let request = self.request(id, &bytes);
        let reply = self
            .session
            .patch(request.clone(), &mut bytes.as_slice())
            .await
            .unwrap();
        (request, reply)
    }
    async fn receipt(&self, id: &Value, actor: String) -> Value {
        self.session.request(json!({"correlation_id":"ee".repeat(16),"method":"hub.receipt","target":self.target,"params":{"operation_id":id},"context":{"actor":actor},"timeout_ms":10000})).await.unwrap()
    }
    async fn restart(&mut self) {
        self.serving.0.abort();
        let _ = (&mut self.serving.0).await;
        let authority = Authority::open(self.root.path().join("authority.db")).unwrap();
        let receiver =
            MockPatchReceiver::open(authority, self.config.clone(), Arc::new(|| Some(NOW)))
                .unwrap();
        let session = self.device_session.clone();
        self.serving = ServingTask(tokio::spawn(async move {
            let _ = session.serve(Arc::new(receiver)).await;
        }));
    }
    async fn close(mut self) {
        self.serving.0.abort();
        let _ = (&mut self.serving.0).await;
        self.endpoint.close().await;
        self.hub.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_preinstall_reopen_completes_original_queued_id_without_retransmission() {
    let mut f = Fixture::new().await;
    let value = f.patch(&f.files(), 5);
    let bytes = wire::encode(&value).unwrap();
    let request = f.request(30, &bytes);
    let op = PatchOperation::new(f.hub.id(), &request).unwrap();
    let store = PatchStore::new(f.authority.clone()).unwrap();
    let pins = PatchPins {
        hub: f.hub.id(),
        device: f.endpoint.id(),
        grant_generation: 7,
        delegation_generation: 9,
    };
    // Real queued SQL admission, deliberately before receiver completion. This
    // is a local trusted seam, NOT a SIGKILL or wire admission proof.
    assert_eq!(
        store
            .admit(
                &op,
                &Patch::decode(&bytes).unwrap(),
                &pins,
                || Some(NOW),
                || Ok(())
            )
            .unwrap()["state"],
        "queued"
    );
    assert!(store.staged(&f.hub.id(), &f.target).unwrap().is_none());
    f.restart().await;
    let terminal = f
        .receipt(&request["correlation_id"], format!("hub:{}", f.hub.id()))
        .await;
    assert_eq!(terminal["result"]["state"], "applied");
    assert_eq!(
        terminal["result"]["operation_id"],
        request["correlation_id"]
    );
    assert!(store.pending(f.hub.id(), &f.target, 0).unwrap().is_empty());
    assert_eq!(
        store
            .staged(&f.hub.id(), &f.target)
            .unwrap()
            .unwrap()
            .files(),
        &f.files()
    );
    f.restart().await;
    assert_eq!(
        f.receipt(&request["correlation_id"], format!("hub:{}", f.hub.id()))
            .await,
        terminal
    );
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_preinstall_wire_retains_original_receipt_scope_and_reopen() {
    let mut f = Fixture::new().await;
    let value = f.patch(&f.files(), 5);
    let (request, reply) = f.send(2, &value).await;
    assert_eq!(reply["result"]["state"], "applied");
    assert_eq!(f.send(2, &value).await.1, reply);
    let store = PatchStore::new(f.authority.clone()).unwrap();
    let staged = store.staged(&f.hub.id(), &f.target).unwrap().unwrap();
    assert_eq!(staged.files(), &f.files());
    assert_eq!(staged.generation(), 5);
    assert_eq!(
        f.receipt(&request["correlation_id"], format!("hub:{}", f.hub.id()))
            .await["result"],
        reply["result"]
    );
    let foreign = format!("hub:{}", SecretKey::from_bytes(&[9; 32]).public());
    let denied = f.receipt(&request["correlation_id"], foreign.clone()).await;
    let unknown = f.receipt(&json!("ff".repeat(16)), foreign).await;
    assert_eq!(denied["error"]["code"], "not_found");
    assert_eq!(denied["error"], unknown["error"]);
    // Retire the handler, reopen original SQL and serve again on the real link.
    f.restart().await;
    assert_eq!(f.send(2, &value).await.1, reply);
    assert_eq!(
        f.receipt(&request["correlation_id"], format!("hub:{}", f.hub.id()))
            .await["result"],
        reply["result"]
    );
    assert!(!f.root.path().join("wal").exists());
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_preinstall_wire_rejects_replay_base_paths_signature_and_oversize() {
    let f = Fixture::new().await;
    let valid = f.patch(&f.files(), 5);
    assert_eq!(f.send(2, &valid).await.1["result"]["state"], "applied");
    let store = PatchStore::new(f.authority.clone()).unwrap();
    let mut cases = vec![(3, valid.clone(), "conflict")];
    let mut base = f.patch(&f.files(), 6);
    base["base"] = valid["revision"].clone();
    f.sign(&mut base);
    cases.push((4, base, "conflict"));
    let mut path = f.patch(&f.files(), 6);
    path["files"][0]["path"] = json!("../private");
    f.sign(&mut path);
    cases.push((5, path, "invalid_argument"));
    let mut revision = f.patch(&f.files(), 6);
    revision["revision"] = json!("ff".repeat(32));
    f.sign(&mut revision);
    cases.push((6, revision, "invalid_argument"));
    for (id, value, code) in cases {
        let (request, reply) = f.send(id, &value).await;
        assert_eq!(reply["result"]["state"], "failed", "{reply}");
        assert_eq!(reply["result"]["error"]["code"], code);
        assert_eq!(f.send(id, &value).await.1, reply);
        assert_eq!(
            store
                .receipt(
                    &PatchOperation::new(f.hub.id(), &request).unwrap(),
                    || Some(NOW)
                )
                .unwrap(),
            Some(reply["result"].clone())
        );
    }
    let mut forged = f.patch(&f.files(), 6);
    forged["signature"] = json!("00".repeat(64));
    let (request, reply) = f.send(7, &forged).await;
    assert_eq!(reply["error"]["code"], "unauthenticated");
    assert!(
        store
            .receipt(
                &PatchOperation::new(f.hub.id(), &request).unwrap(),
                || Some(NOW)
            )
            .unwrap()
            .is_none()
    );
    let bytes = wire::encode(&valid).unwrap();
    let mut oversize = f.request(8, &bytes);
    oversize["params"]["size"] = json!(67108865u64);
    assert!(
        f.session
            .patch(oversize, &mut bytes.as_slice())
            .await
            .is_err()
    );
    assert_eq!(
        store
            .staged(&f.hub.id(), &f.target)
            .unwrap()
            .unwrap()
            .generation(),
        5
    );
    // A higher-generation replacement is still initial staging, not live apply.
    let mut replacement = f.files();
    replacement.insert("payload".into(), "00".into());
    assert_eq!(
        f.send(9, &f.patch(&replacement, 6)).await.1["result"]["state"],
        "applied"
    );
    assert_eq!(
        store
            .staged(&f.hub.id(), &f.target)
            .unwrap()
            .unwrap()
            .files(),
        &replacement
    );
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_preinstall_wire_enforces_actual_abi_manifest_and_provenance() {
    let f = Fixture::new().await;
    let mut invalid = Vec::new();
    let mut missing = f.files();
    missing.remove("bin/step.wasm");
    invalid.push(missing);
    let mut abi = f.files();
    let wasm = b"\0asm\x01\0\0\0";
    abi.insert("bin/step.wasm".into(), hex::encode(wasm));
    let mut record = wire::decode(&hex::decode(&abi["build/provenance.cbor"]).unwrap()).unwrap();
    record["rewritten_sha256"] = json!(hash(wasm));
    abi.insert(
        "build/provenance.cbor".into(),
        hex::encode(wire::encode(&record).unwrap()),
    );
    invalid.push(abi);
    let mut provenance = f.files();
    provenance.insert("build/provenance.cbor".into(), "00".into());
    invalid.push(provenance);
    let mut identity = f.files();
    let mut manifest: Value =
        serde_json::from_slice(&hex::decode(&identity["manifest.json"]).unwrap()).unwrap();
    manifest["id"] = json!(format!(
        "coglet:{}",
        SecretKey::from_bytes(&[8; 32]).public()
    ));
    identity.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    invalid.push(identity);
    let mut capability = f.files();
    manifest["id"] = json!(f.target);
    manifest["required_capabilities"] = json!(["test.echo"]);
    capability.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    invalid.push(capability);
    for (i, files) in invalid.iter().enumerate() {
        let (_, reply) = f.send(10 + i as u8, &f.patch(files, 1)).await;
        assert_eq!(reply["result"]["state"], "failed", "{reply}");
        assert_eq!(reply["result"]["error"]["code"], "invalid_argument");
    }
    assert!(
        PatchStore::new(f.authority.clone())
            .unwrap()
            .staged(&f.hub.id(), &f.target)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.send(20, &f.patch(&f.files(), 1)).await.1["result"]["state"],
        "applied"
    );
    f.authority.revoke_peer(f.hub.id()).unwrap();
    assert_eq!(
        f.send(21, &f.patch(&f.files(), 2)).await.1["error"]["code"],
        "permission_denied"
    );
    assert_eq!(
        PatchStore::new(f.authority.clone())
            .unwrap()
            .staged(&f.hub.id(), &f.target)
            .unwrap()
            .unwrap()
            .generation(),
        1
    );
    f.close().await;
}
