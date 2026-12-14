use super::lifecycle::{WAT, sign};
use coglet_hub::{
    Error, Kernel, Registration, Result,
    kernel::promotion::{
        BoundaryIntent, BuiltCandidate, GateAuthority, GateBinding, GateReport, PromotionAuthority,
        PromotionBoundary, PromotionCaller, TicketLink, TicketRules,
    },
};
use coglet_mock::lifecycle::LifecyclePeer;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    transport::{ALPN, ManageError, ManageStream, OperationHandler, RequestContext, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

pub const EXPIRES: u64 = 1000;
const METHODS: [&str; 2] = ["manage.patch", "hub.receipt"];

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

// Test-only policy/build/ticket authorities. DeviceHandler validates the actual
// Wasm/manifest/provenance structure and owns the durable receiver effects.
pub struct FixtureAuthority {
    files: BTreeMap<String, String>,
    proposer: PromotionCaller,
    promoter: PromotionCaller,
}

impl GateAuthority for FixtureAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> Result<()> {
        Ok(())
    }
}

impl PromotionAuthority for FixtureAuthority {
    fn now_ms(&self) -> Result<u64> {
        Ok(10)
    }

    fn authorize(&self, caller: &PromotionCaller, _: &str, operation: &str) -> Result<String> {
        match operation {
            "propose" if caller == &self.proposer => Ok("proposal-scope".into()),
            "promote" if caller == &self.promoter => Ok("promote-scope".into()),
            _ => Err(Error::Denied),
        }
    }

    fn built_candidate(&self, _: &GateBinding) -> Result<BuiltCandidate> {
        Ok(BuiltCandidate {
            wasm_sha256: digest(&hex::decode(&self.files["bin/step.wasm"]).unwrap()),
            signature_ref: "fixture:build".into(),
        })
    }

    fn approval(&self, _: &PromotionCaller, _: &GateBinding, _: &str, _: &str) -> Result<()> {
        Err(Error::Denied)
    }

    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> Result<()> {
        Ok(())
    }

    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        if files != &self.files {
            return Err(Error::Denied);
        }
        Ok(())
    }

    fn ticket(
        &self,
        caller: &PromotionCaller,
        _: &GateBinding,
        ticket: &TicketLink,
        _: &Value,
        _: &BuiltCandidate,
    ) -> Result<TicketRules> {
        if caller != &self.proposer || Some(ticket) != self.proposer.ticket.as_ref() {
            return Err(Error::Denied);
        }
        Ok(TicketRules {
            required: vec![],
            human_approval: false,
        })
    }
}

pub struct Signer {
    key: SecretKey,
    files: BTreeMap<String, String>,
    pub calls: AtomicU64,
}
impl PromotionBoundary for Signer {
    fn prepare(&self, binding: &GateBinding, generation: u64) -> Result<BoundaryIntent> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut value = json!({
            "revision":binding.candidate,"generation":generation,"signature":"0".repeat(128),
            "files":self.files.iter().map(|(path,bytes)| json!({"path":path,"bytes":bytes})).collect::<Vec<_>>()
        });
        let patch = Patch::from_value(value.clone()).unwrap();
        let preimage = patch
            .preimage(&self.key.public().to_string(), &binding.coglet)
            .unwrap();
        value["signature"] = json!(hex::encode(self.key.sign(&preimage).to_bytes()));
        let patch = wire::encode(&value).unwrap();
        Ok(BoundaryIntent {
            sha256: digest(&patch),
            patch,
            base_files: BTreeMap::new(),
        })
    }
}

pub struct Receiver {
    inner: DeviceHandler,
    pub requests: Mutex<Vec<Value>>,
    pub replies: Mutex<Vec<Value>>,
    pub hold_patch_reply: AtomicBool,
    pub patch_applied: Notify,
    pub release: Notify,
    pub wrong_id_once: AtomicBool,
}

impl OperationHandler for Receiver {
    fn handle(
        &self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + '_>> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request.clone());
            let mut reply = self.inner.handle(context, request.clone()).await;
            if self.wrong_id_once.swap(false, Ordering::SeqCst) {
                reply["result"]["operation_id"] = json!("ff".repeat(16));
            }
            self.replies.lock().unwrap().push(reply.clone());
            reply
        })
    }

    fn handle_manage<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
        stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request.clone());
            let reply = self.inner.handle_manage(context, request, stream).await?;
            self.replies.lock().unwrap().push(reply.clone());
            if self.hold_patch_reply.swap(false, Ordering::SeqCst) {
                assert_eq!(reply["result"]["state"], "applied");
                self.patch_applied.notify_one();
                self.release.notified().await;
            }
            Ok(reply)
        })
    }
}

pub struct Rig {
    pub k: Kernel,
    pub target: String,
    pub operation: String,
    pub authority: Arc<FixtureAuthority>,
    pub receiver: Arc<Receiver>,
    pub clock: Arc<AtomicU64>,
    pub signer: Arc<Signer>,
    pub context: Value,
    pub router: Endpoint,
    device_key: SecretKey,
    root: tempfile::TempDir,
}

impl Rig {
    pub async fn new(ticket: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let hub_key = SecretKey::generate();
        let device_key = SecretKey::generate();
        let coglet_key = SecretKey::generate();
        let router = LifecyclePeer::bind(hub_key.clone()).await.unwrap();
        let target = format!("coglet:{}", coglet_key.public());
        let hub = router.id();
        let device = device_key.public();
        let clock = Arc::new(AtomicU64::new(1));
        let k = Self::open(root.path(), hub, clock.clone());
        let grants: Vec<_> = METHODS
            .iter()
            .map(|method| Grant {
                method: (*method).into(),
                target: Some(target.clone()),
                expires: EXPIRES,
                generation: 1,
            })
            .collect();
        k.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = k
            .invite(device, Duration::from_secs(60), grants.clone())
            .await
            .unwrap();
        let enrolled = k.handle(
            RequestContext { peer:device,local:hub,deadline:tokio::time::Instant::now()+Duration::from_secs(5), invocation:Arc::new(()) },
            json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
               "correlation_id":"11".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}}),
        ).await;
        assert_eq!(enrolled["type"], "reply", "{enrolled}");
        let delegation = sign(
            &coglet_key,
            json!({"purpose":"delegation","hub":hub.to_string(),
            "device":device.to_string(),"coglet":target,"generation":1,"expires":EXPIRES,"methods":METHODS}),
        );
        k.register(Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 1,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![],
        })
        .await
        .unwrap();
        k.bind_policy_registry(&target, "application", "repo:fixture")
            .await
            .unwrap();
        let revision = "ab".repeat(16);
        let policy = json!({"version":"0.1","status":"FROZEN","coglet":target,"revision":revision,
            "control_role":"application","human_approval":false,
            "gates":[{"kind":"journal_replay","suite":"replay-v1","max_age_ms":100}],
            "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":10,
                "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
        k.install_policy(wire::encode(&policy).unwrap(), None)
            .await
            .unwrap();

        let proposer = PromotionCaller {
            actor: format!("coglet:{}", "1".repeat(64)),
            ticket: Some(link("12")),
        };
        let promoter = PromotionCaller {
            actor: format!("coglet:{}", "2".repeat(64)),
            ticket: ticket.then(|| link("34")),
        };
        let mut context = json!({"actor":promoter.actor});
        if let Some(ticket) = &promoter.ticket {
            context["ticket"] = json!(ticket.ticket_id);
        }
        let files = code(&target);
        let authority = Arc::new(FixtureAuthority {
            files: files.clone(),
            proposer: proposer.clone(),
            promoter: promoter.clone(),
        });
        let candidate = code_tree_hash(&files).unwrap();
        let proposal = json!({"version":"0.1","correlation_id":"22".repeat(16),"op":"propose","coglet":target,
            "candidate":candidate,"base":null,"expected_generation":0,"policy_revision":revision,
            "gates":[{"kind":"journal_replay","suite":"replay-v1","candidate":candidate,"base":null,
                "policy_revision":revision,"checked_at_ms":1,"status":"passed","evidence_ref":"fixture:replay"}]});
        let reply = wire::decode(
            &k.promotion_request(
                proposer,
                wire::encode(&proposal).unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(reply["result"]["state"], "proposed", "{reply}");
        let promote = json!({"version":"0.1","correlation_id":"33".repeat(16),"op":"promote","coglet":target,
            "proposal_id":reply["result"]["proposal_id"],"expected_generation":0});
        let signer = Arc::new(Signer {
            key: hub_key,
            files,
            calls: AtomicU64::new(0),
        });
        let reply = wire::decode(
            &k.promotion_request(
                promoter.clone(),
                wire::encode(&promote).unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(reply["result"]["state"], "activating", "{reply}");
        let db = Connection::open(root.path().join("kernel.db")).unwrap();
        let operation = db
            .query_row(
                "SELECT operation_id FROM promotion_unsigned_intents_v1",
                [],
                |r| r.get(0),
            )
            .unwrap();

        let device_authority = Authority::open(root.path().join("device.db")).unwrap();
        device_authority
            .open_window(Duration::from_secs(60))
            .unwrap();
        let invite = device_authority
            .issue_invite(hub, Duration::from_secs(60), grants.clone())
            .unwrap();
        device_authority.enroll(hub, Some(&invite)).unwrap();
        let scope = Scope {
            actor: promoter.actor,
            ticket: promoter.ticket.map(|t| t.ticket_id),
        };
        for grant in &grants {
            device_authority
                .provision_scope(hub, &scope, grant)
                .unwrap();
        }
        device_authority
            .accept_delegation(hub, device, &target, &delegation, || Some(1))
            .unwrap();
        let kill = root.path().join("kill.json");
        std::fs::write(&kill, b"{\"latched\":false}").unwrap();
        let receiver = DeviceHandler::new(
            DeviceConfig {
                hub,
                device,
                wal_root: root.path().join("wal"),
                quarantine: root.path().join("quarantine"),
                catalog: json!([]),
                grants: json!({"coglet":target,"operations":[],"resources":[]}),
                kill_switch: Some(kill),
                targets: BTreeMap::from([(
                    target.clone(),
                    TargetPin {
                        trusted_extension_catalog: None,
                        trusted_extension_catalogs: None,
                        contract_profile: Default::default(),
                        gateway_origin: None,
                        grant_generation: 1,
                        delegation_generation: 1,
                        native_schedule: None,
                        manage: Default::default(),
                        trace_archive: None,
                    },
                )]),
                adapter: None,
                profile: None,
            },
            device_authority,
            root.path().join("unused-legacy-validator"),
            Arc::new(|| Some(1)),
        )
        .unwrap();
        let receiver = Arc::new(Receiver {
            inner: receiver,
            requests: Mutex::default(),
            replies: Mutex::default(),
            hold_patch_reply: AtomicBool::new(false),
            patch_applied: Notify::new(),
            release: Notify::new(),
            wrong_id_once: AtomicBool::new(false),
        });
        Self {
            k,
            target,
            operation,
            authority,
            receiver,
            signer,
            clock,
            context,
            router,
            device_key,
            root,
        }
    }

    pub fn db(&self) -> Connection {
        let db = Connection::open(self.root.path().join("kernel.db")).unwrap();
        coglet_hub::sqlite::busy_timeout(&db, Duration::from_secs(2)).unwrap();
        db
    }

    pub fn device_db(&self) -> Connection {
        let db = Connection::open(self.root.path().join("device.db")).unwrap();
        coglet_hub::sqlite::busy_timeout(&db, Duration::from_secs(2)).unwrap();
        db
    }

    pub fn reopen(&self) -> Kernel {
        Self::open(self.root.path(), self.router.id(), self.clock.clone())
    }

    fn open(root: &std::path::Path, hub: iroh::EndpointId, clock: Arc<AtomicU64>) -> Kernel {
        Kernel::open(
            root,
            hub,
            Arc::new(move || Some(clock.load(Ordering::SeqCst))),
        )
        .unwrap()
    }

    pub async fn bind_device(&self) -> Endpoint {
        LifecyclePeer::bind(self.device_key.clone()).await.unwrap()
    }

    pub async fn connect_with_wrong_role(&self) -> (Endpoint, Session) {
        struct Enroll;
        impl OperationHandler for Enroll {
            fn handle(
                &self,
                ctx: RequestContext,
                request: Value,
            ) -> Pin<Box<dyn Future<Output = Value> + Send + '_>> {
                Box::pin(async move {
                    assert_eq!(request["method"], "hub.enroll");
                    json!({"type":"reply","correlation_id":request["correlation_id"],
                        "result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
                })
            }
        }
        let device = self.bind_device().await;
        let (outgoing, incoming) = tokio::join!(self.router.connect(device.addr(), ALPN), async {
            device.accept().await.unwrap().await.unwrap()
        });
        let remote = Session::new(incoming, device.id(), Role::Hub).unwrap();
        tokio::spawn(remote.serve(Arc::new(Enroll)));
        let local = Session::new(outgoing.unwrap(), self.router.id(), Role::Device).unwrap();
        let reply = local.request(json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
            "correlation_id":"44".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":null}})).await.unwrap();
        assert_eq!(reply["type"], "reply", "{reply}");
        assert_eq!(local.selected_version(), Some("2.0"));
        (device, local)
    }

    pub async fn connect(&self) -> (LifecyclePeer, Session) {
        self.connect_as(self.device_key.clone()).await
    }

    pub async fn connect_as(&self, key: SecretKey) -> (LifecyclePeer, Session) {
        let invite = if key.public() == self.device_key.public() {
            None
        } else {
            Some(
                self.k
                    .invite(key.public(), Duration::from_secs(60), vec![])
                    .await
                    .unwrap(),
            )
        };
        let device = LifecyclePeer::bind(key).await.unwrap();
        let (peer, device, hub) =
            LifecyclePeer::connect(device, &self.router, self.receiver.clone())
                .await
                .unwrap();
        let service = self.k.clone();
        tokio::spawn(hub.clone().serve(Arc::new(service)));
        let reply = device.request(json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
            "correlation_id":"44".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}})).await.unwrap();
        (peer, {
            assert_eq!(reply["type"], "reply", "{reply}");
            hub
        })
    }

    pub fn attempts(&self) -> i64 {
        self.db()
            .query_row(
                "SELECT count(*) FROM promotion_dispatch_attempts",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    pub fn receipts(&self) -> i64 {
        self.db()
            .query_row(
                "SELECT count(*) FROM promotion_dispatch_receipts",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    pub async fn dispatch(&self, session: Session) -> Result<Value> {
        self.k
            .dispatch_promotion(
                &self.target,
                &self.operation,
                session,
                self.authority.clone(),
                self.signer.clone(),
            )
            .await
    }
}

fn link(byte: &str) -> TicketLink {
    TicketLink {
        ticket_id: byte.repeat(16),
        revision: 1,
        evidence_ref: "fixture:ticket".into(),
    }
}

fn code(target: &str) -> BTreeMap<String, String> {
    let wasm = wat::parse_str(WAT).unwrap();
    let manifest = json!({"version":"1.0","id":target,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute":10000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":2,
            "wall_time_us":100000,"max_events":16,"host_bytes":65536}});
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),
        "policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),
        "original_sha256":digest(&wasm),"rewritten_sha256":digest(&wasm)});
    BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(wasm)),
        (
            "manifest.json".into(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
        (
            "build/provenance.cbor".into(),
            hex::encode(wire::encode(&record).unwrap()),
        ),
    ])
}
