use coglet_hub::{
    Store,
    build::{Artifact, Candidate, Delegation, SignRequest},
};
use coglet_proto::authority::Authority;
use serde_json::json;
use tempfile::TempDir;

pub struct Signing {
    pub root: TempDir,
    pub store: Store,
    pub authority: Authority,
    pub hub: iroh::SecretKey,
    pub provision: Delegation,
    pub request: SignRequest,
}
impl Signing {
    pub fn new() -> Self {
        let hub = iroh::SecretKey::from_bytes(&[8; 32]);
        // Coglet key exists ONLY in fixture provisioning; never passed to builder.
        let key = iroh::SecretKey::from_bytes(&[7; 32]);
        let statement = json!({"purpose":"delegation","hub":hub.public().to_string(),"coglet":format!("coglet:{}",key.public()),"device":iroh::SecretKey::from_bytes(&[9;32]).public().to_string(),"generation":1,"expires":1000,"methods":["manage.patch","hub.install","hub.start"]});
        let signature =
            key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
        let provision = Delegation {
            id: "fixture-delegation".into(),
            signed: json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
        };
        drop(key);
        let request = SignRequest {
            uid: 42,
            operation_id: "ab".repeat(16),
            delegation_id: provision.id.clone(),
            base: None,
            generation: 1,
        };
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("kernel.db");
        let store = Store::open(&database).unwrap();
        let authority = Authority::open(&database).unwrap();
        authority
            .accept_delegation(
                hub.public(),
                iroh::SecretKey::from_bytes(&[9; 32]).public(),
                provision.signed["statement"]["coglet"].as_str().unwrap(),
                &provision.signed,
                || Some(100),
            )
            .unwrap();
        Self {
            root,
            store,
            authority,
            hub,
            provision,
            request,
        }
    }
    pub fn sign(
        &mut self,
        candidate: Candidate,
        clock: impl Fn() -> Option<u64>,
    ) -> coglet_hub::Result<Artifact> {
        candidate.sign_and_retain(
            &mut self.store,
            &self.request,
            &self.provision,
            &self.hub,
            &self.authority,
            clock,
        )
    }
    pub fn absent(&self) {
        assert!(
            self.store
                .build_artifact(self.request.uid, &self.request.operation_id)
                .unwrap()
                .is_none()
        );
    }
}
