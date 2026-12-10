//! Real native original emitter and a pinned encrypted peer; no invented clock.
use super::*;
use coglet_hub::{
    Store,
    memory_boundary::Witness,
    peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin},
    work_router::{WitnessPin, WorkLink, WorkRole},
};
use coglet_proto::peering::{
    PEERING_ALPN, PeerClockSample, PeeringBinding, PeeringContext, PeeringHandler, PeeringSession,
    peer_accepted, peer_enrolled,
};
use coglet_proto::transport::TransportError;
use coglet_runtime::{NativeEngine, RuntimeService, TrustedExtensionCatalog};
use std::{future::Future, pin::Pin, sync::Mutex};

pub fn provision(rig: &Rig, router: &SecretKey, peer: &SecretKey, origin: &str) -> WorkLink {
    let path = rig.root.join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let hub = router.public();
    let key = SecretKey::from_bytes(&[0x52; 32]);
    assert_eq!(rig.coglet, format!("coglet:{}", key.public()));
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(rig.coglet.clone()),
        generation: 5,
        expires: u64::MAX,
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":rig.coglet,"hub":hub.to_string(),
        "device":rig.device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub, rig.device, &rig.coglet,
        &json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
        || Some(10)).unwrap();
    let witness = Witness {
        hub,
        device: rig.device,
        target: rig.coglet.clone(),
        scope,
        grant,
        delegation_generation: 4,
    };
    let link = WorkLink {
        role: WorkRole::Executor,
        household: "77".repeat(16),
        local_router: format!("hub:{hub}"),
        remote_router: format!("hub:{}", peer.public()),
        origin: origin.into(),
        owner: format!("coglet:{}", "0b".repeat(32)),
        executor: rig.coglet.clone(),
        send_actor: "b2".repeat(32),
        recv_actor: "a1".repeat(32),
        send_ticket: None,
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&witness),
    };
    store.work_router_pin_link(&link).unwrap();
    store
        .peering_pin_link(&PeerLinkPin {
            household: link.household.clone(),
            local_router: link.local_router.clone(),
            remote_router: link.remote_router.clone(),
            attending: link.remote_router.clone(),
        })
        .unwrap();
    for (sender, origin, actor) in [
        (&link.remote_router, &link.origin, &link.recv_actor),
        (&link.local_router, &link.executor, &link.send_actor),
    ] {
        store
            .peering_pin_origin_binding(&OriginBinding {
                sender: sender.clone(),
                origin: origin.clone(),
                actor: actor.clone(),
                ticket: None,
            })
            .unwrap();
    }
    for (capability, sender, receiver, origin, target) in [
        (
            "intent.request",
            &link.remote_router,
            &link.local_router,
            &link.origin,
            &link.executor,
        ),
        (
            "intent.report",
            &link.local_router,
            &link.remote_router,
            &link.executor,
            &link.origin,
        ),
    ] {
        store
            .peering_pin_route(&PeerRoutePin {
                household: link.household.clone(),
                sender: sender.clone(),
                receiver: receiver.clone(),
                origin: origin.clone(),
                target: target.clone(),
                capability: capability.into(),
            })
            .unwrap();
        for layer in AuthorityLayer::ALL {
            store
                .peering_set_layer_grant(layer, capability, true)
                .unwrap();
        }
    }
    link
}

pub struct Original {
    pub runtime: Arc<Mutex<RuntimeService>>,
    engine: NativeEngine,
    inputs: Value,
    pub actions: Vec<Value>,
}
impl Original {
    pub fn new(root: &Path, link: &WorkLink, ask_deadline_us: u64) -> Self {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["id"] = json!(link.origin);
        setup["manifest"]["required_capabilities"] = json!(["intent.request"]);
        setup["manifest"]["exclusive_outputs"] = json!([]);
        setup["inputs"]["grants"] = json!(["intent.request"]);
        let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000,
            "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
        setup["manifest"]["budgets"] = budgets.clone();
        setup["inputs"]["budgets"] = budgets.clone();
        let actions: Vec<Value> = [(1, "remember", MARKER), (2, "recall", "cobalt otter"), (3, "ask", "repeat the compass phrase")].into_iter().map(|(n, kind, text)| {
            let request = correlation(0x500 + n);
            let deadline = if kind == "ask" { ask_deadline_us } else { 25_000_000 };
            json!({"coglet":link.origin,"id":request,"correlation_id":correlation(0x800 + n),
                "capability":"intent.request","deadline":deadline,
                "args":{"request":request,"owner":link.owner,"executor":link.executor,
                    "turn":correlation(n),"call":request,"epoch":1,"deadline":deadline,"kind":kind,"text":text}})
        }).collect();
        let mut data = String::new();
        let mut calls = String::new();
        for (i, action) in actions.iter().enumerate() {
            let raw = coglet_runtime::cbor(action).unwrap();
            let escaped: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
            let ptr = i * 2048;
            data.push_str(&format!("(data (i32.const {ptr}) \"{escaped}\")"));
            calls.push_str(&format!("local.get $step i64.const {} i64.eq if i32.const {ptr} i32.const {} call $emit drop end ", i + 1, raw.len()));
        }
        let code = wat::parse_str(format!(
            r#"(module
            (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
            (memory (export "memory") 1 2) {data}
            (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
            (func (export "handle") (param i32 i32) (param $step i64) (param i64 i64) (result i32)
                {calls} i32.const 0))"#
        ))
        .unwrap();
        setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
        let mut provenance = wire::decode(
            &hex::decode(
                setup["initial_files"]["/code/build/provenance.cbor"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        provenance["rewritten_sha256"] = json!(hash(&code));
        setup["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(wire::encode(&provenance).unwrap()));
        let catalog =
            TrustedExtensionCatalog::from_pinned_bytes(CATALOG.as_bytes(), CATALOG_PIN).unwrap();
        let runtime =
            RuntimeService::open_with_catalog(&root.join("original.wal"), &setup, 128, catalog)
                .unwrap();
        let engine = NativeEngine::new(code, &budgets, 16 * 1024 * 1024, 256 * 1024).unwrap();
        let mut this = Self {
            runtime: Arc::new(Mutex::new(runtime)),
            engine,
            inputs: setup["inputs"].clone(),
            actions,
        };
        this.step(None); // Genuine no-effect native step establishes the epoch before anchoring.
        this.runtime.lock().unwrap().supervised_now().unwrap();
        this
    }
    fn step(&mut self, expected: Option<Value>) {
        let mut runtime = self.runtime.lock().unwrap();
        let now = if expected.is_some() {
            runtime.supervised_now().unwrap()
        } else {
            1000
        };
        let mut inputs = self.inputs.clone();
        inputs["logical_time"] = json!(now);
        let mut event = inputs["events"][0].clone();
        event["logical_time"] = json!(now);
        event["seq"] = json!(if expected.is_some() {
            runtime.records().len() as u64 + 1
        } else {
            1
        });
        runtime.enqueue(event).unwrap();
        let result = runtime
            .run_next(&inputs, &mut self.engine)
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed", "{result}");
        assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(
            result["journal"]["actions"],
            expected.map(|a| json!([a])).unwrap_or(json!([]))
        );
    }
    pub fn emit(&mut self, index: usize) -> Value {
        let action = self.actions[index].clone();
        self.step(Some(action.clone()));
        // This API refuses actions that were not committed by this live native instance.
        let pin = RuntimeService::work_request_binding_pin(&action).unwrap();
        self.runtime
            .lock()
            .unwrap()
            .supervised_work_request_binding(action["id"].as_str().unwrap(), &pin)
            .unwrap();
        action
    }
}

pub struct Peer {
    pub original: Arc<Mutex<RuntimeService>>,
    pub link: WorkLink,
    pub remote: iroh::EndpointId,
    pub reports: Mutex<BTreeMap<String, Value>>,
    pub samples: Mutex<Vec<(String, String, String)>>,
    pub actions: Vec<Value>,
}
impl PeeringHandler for Peer {
    fn supports_work_clock(&self) -> bool {
        true
    }
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(ctx.peer, self.remote);
            for (key, expected) in [
                ("household", &self.link.household),
                ("sender", &self.link.local_router),
                ("receiver", &self.link.remote_router),
                ("attending", &self.link.remote_router),
            ] {
                assert_eq!(request[key], *expected);
            }
            peer_enrolled(request["correlation_id"].as_str().unwrap())
        })
    }
    fn handle_work_clock<'a>(
        &'a self,
        binding: PeeringBinding,
        coglet: &'a str,
        request: &'a str,
        pin: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PeerClockSample, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if !binding.is_current() || binding.peer() != self.remote || coglet != self.link.origin
            {
                return Err(TransportError("wrong original peer/runtime".into()));
            }
            let action = self
                .actions
                .iter()
                .find(|a| a["id"] == request)
                .ok_or_else(|| TransportError("unknown original action".into()))?;
            if RuntimeService::work_request_binding_pin(action).map_err(TransportError)? != pin {
                return Err(TransportError("wrong original binding".into()));
            }
            let s = self
                .original
                .lock()
                .unwrap()
                .supervised_work_request_binding(request, pin)
                .map_err(TransportError)?;
            self.samples.lock().unwrap().push((
                request.into(),
                s.anchor().into(),
                s.instance().into(),
            ));
            Ok(PeerClockSample {
                coglet: s.coglet().into(),
                anchor: s.anchor().into(),
                instance: s.instance().into(),
                logical_us: s.logical_us(),
                continuous_us: s.continuous_us(),
            })
        })
    }
    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert!(ctx.mutual_enrolled);
            assert_eq!(ctx.peer, self.remote);
            for (key, expected) in [
                ("household", &self.link.household),
                ("sender", &self.link.local_router),
                ("receiver", &self.link.remote_router),
                ("origin", &self.link.executor),
                ("target", &self.link.origin),
                ("actor", &self.link.send_actor),
            ] {
                assert_eq!(request[key], *expected);
            }
            assert_eq!(request["capability"], "intent.report");
            let report = &request["payload"];
            let id = report["request"].as_str().unwrap();
            let action = self.actions.iter().find(|a| a["id"] == id).unwrap();
            for k in [
                "request", "owner", "executor", "turn", "call", "epoch", "deadline",
            ] {
                assert_eq!(report[k], action["args"][k], "report tuple {k}");
            }
            assert_eq!(request["deadline"], action["args"]["deadline"]);
            assert_eq!(report["status"], "succeeded", "{report}");
            assert!(
                report["summary"].as_str().unwrap().contains(MARKER),
                "{report}"
            );
            assert!(
                self.reports
                    .lock()
                    .unwrap()
                    .insert(id.into(), report.clone())
                    .is_none(),
                "duplicate report"
            );
            peer_accepted(request["correlation_id"].as_str().unwrap())
        })
    }
}

pub struct Connection {
    pub session: PeeringSession,
    task: tokio::task::JoinHandle<()>,
    endpoint: iroh::Endpoint,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.session.revoke();
        self.task.abort();
    }
}
impl Connection {
    pub async fn open(
        peer_key: &SecretKey,
        host: iroh::EndpointId,
        listen: std::net::SocketAddr,
        peer: Arc<Peer>,
    ) -> Self {
        let endpoint = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .secret_key(peer_key.clone())
            .alpns(vec![PEERING_ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
            .await
            .unwrap();
        let conn = tokio::time::timeout(
            Duration::from_secs(10),
            endpoint.connect(
                iroh::EndpointAddr::new(host).with_ip_addr(listen),
                PEERING_ALPN,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let session = PeeringSession::new(conn, endpoint.id()).unwrap();
        let serving = session.clone();
        let handler = peer.clone();
        let task = tokio::spawn(async move {
            let _ = serving.serve(handler).await;
        });
        let request = json!({"method":"peer.enroll","correlation_id":correlation(0xe00),"household":peer.link.household,
            "sender":peer.link.remote_router,"receiver":peer.link.local_router,"attending":peer.link.remote_router,
            "offer":{"versions":["0.3","0.1"]}});
        let enrolled = session.enroll(request).await.unwrap();
        assert_eq!(enrolled["selection"]["version"], "0.3");
        tokio::time::timeout(Duration::from_secs(10), async {
            while !session.is_mutually_enrolled() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("bilateral encrypted enrollment");
        Self {
            session,
            task,
            endpoint,
        }
    }
    pub async fn close(&self) {
        self.session.revoke();
        self.task.abort();
        self.endpoint.close().await;
    }
}
pub fn route(link: &WorkLink, action: &Value) -> Value {
    json!({"method":"peer.route","correlation_id":action["correlation_id"],"household":link.household,
        "sender":link.remote_router,"receiver":link.local_router,"origin":link.origin,"target":link.executor,
        "actor":link.recv_actor,"capability":"intent.request","deadline":action["args"]["deadline"],"payload":action["args"]})
}
