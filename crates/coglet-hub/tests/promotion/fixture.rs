use super::*;

pub(crate) fn fixture_files() -> BTreeMap<String, String> {
    BTreeMap::from([(
        "bin/step.wasm".into(),
        hex::encode(wat::parse_str("(module)").unwrap()),
    )])
}
pub(crate) fn fixture_revision() -> String {
    code_tree_hash(&fixture_files()).unwrap()
}
pub(crate) fn fixture_wasm_hash() -> String {
    hex::encode(Sha256::digest(
        hex::decode(&fixture_files()["bin/step.wasm"]).unwrap(),
    ))
}
pub(crate) struct FixtureAuthority;
impl GateAuthority for FixtureAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> coglet_hub::Result<()> {
        Ok(())
    }
}
impl PromotionAuthority for FixtureAuthority {
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> coglet_hub::Result<()> {
        // Exact fixture allowlist only: this is not a production ABI policy.
        if files == &fixture_files() {
            Ok(())
        } else {
            Err(coglet_hub::Error::Invalid)
        }
    }
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        Ok(10)
    }
    fn authorize(&self, _: &PromotionCaller, _: &str, _: &str) -> coglet_hub::Result<String> {
        Ok("grant-v1".into())
    }
    fn built_candidate(&self, _: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        Ok(BuiltCandidate {
            wasm_sha256: fixture_wasm_hash(),
            signature_ref: "artifact:build".into(),
        })
    }
    fn approval(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &str,
        _: &str,
    ) -> coglet_hub::Result<()> {
        Err(coglet_hub::Error::Denied)
    }
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> coglet_hub::Result<()> {
        Ok(())
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &TicketLink,
        _: &Value,
        _: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        Ok(coglet_hub::kernel::promotion::TicketRules {
            required: vec![],
            human_approval: false,
        })
    }
}
pub(crate) async fn setup(root: &std::path::Path) -> (Kernel, EndpointId, String) {
    setup_with_coglet_key(root, &SecretKey::generate()).await
}

pub(crate) async fn setup_with_coglet_key(
    root: &std::path::Path,
    key: &SecretKey,
) -> (Kernel, EndpointId, String) {
    setup_with_methods(root, key, &["manage.patch"]).await
}

pub(crate) async fn setup_with_methods(
    root: &std::path::Path,
    key: &SecretKey,
    methods: &[&str],
) -> (Kernel, EndpointId, String) {
    setup_with_device(root, key, methods, SecretKey::generate().public()).await
}

pub(crate) async fn setup_with_device(
    root: &std::path::Path,
    key: &SecretKey,
    methods: &[&str],
    device: EndpointId,
) -> (Kernel, EndpointId, String) {
    let hub = SecretKey::from_bytes(&[42; 32]).public();
    let target = format!("coglet:{}", key.public());
    let k = Kernel::open(root, hub, Arc::new(|| Some(1))).unwrap();
    k.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = k
        .invite(
            device,
            Duration::from_secs(60),
            methods
                .iter()
                .map(|method| Grant {
                    method: (*method).into(),
                    target: Some(target.clone()),
                    expires: 1000,
                    generation: 3,
                })
                .collect(),
        )
        .await
        .unwrap();
    let context = RequestContext {
        invocation: std::sync::Arc::new(()),
        peer: device,
        local: hub,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    };
    let reply = k
        .handle(
            context,
            json!({"method":"hub.enroll","target":null,"timeout_ms":1000,
        "correlation_id":"11".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}}),
        )
        .await;
    assert_eq!(reply["type"], "reply");
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),
        "generation":9,"expires":1000,"methods":methods});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    k.register(Registration { coglet:target.clone(), device:device.to_string(), grant_generation:3,
        delegation:json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
        events:vec![], actions:vec![] }).await.unwrap();
    k.bind_policy_registry(&target, "application", "repo:game")
        .await
        .unwrap();
    k.install_policy(wire::encode(&policy(&target, "a")).unwrap(), None)
        .await
        .unwrap();
    (k, hub, target)
}
pub(crate) fn policy(target: &str, revision: &str) -> Value {
    json!({"version":"0.1","status":"FROZEN","coglet":target,"revision":revision.repeat(32),
        "control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"replay-v1","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
            "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}})
}
pub(crate) fn caller() -> PromotionCaller {
    PromotionCaller {
        actor: format!("coglet:{}", "1".repeat(64)),
        ticket: None,
    }
}
pub(crate) fn propose(target: &str, id: &str) -> Value {
    json!({"version":"0.1","correlation_id":id.repeat(32),"op":"propose","coglet":target,
        "candidate":fixture_revision(),"base":null,"expected_generation":0,"policy_revision":"a".repeat(32),
        "gates":[{"kind":"journal_replay","suite":"replay-v1","candidate":fixture_revision(),"base":null,
            "policy_revision":"a".repeat(32),"checked_at_ms":1,"status":"passed","evidence_ref":"artifact:replay"}]})
}
pub(crate) async fn request(k: &Kernel, c: PromotionCaller, v: &Value) -> Value {
    wire::decode(
        &k.promotion_request(c, wire::encode(v).unwrap(), Arc::new(FixtureAuthority))
            .await
            .unwrap(),
    )
    .unwrap()
}
