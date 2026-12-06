//! Joined native Gridbot evidence -> proposal -> installed reservation -> actual
//! receiver activation. Admission cuts must not be mistaken for activation.
use super::*;
use coglet_hub::build::operator::{BuildScope, OperatorAuthority};
use coglet_runtime::InstalledPatchBasis;

pub(super) struct Proof {
    native: Value,
    basis: Value,
    receiver: Vec<(String, Vec<Vec<String>>)>,
    requests: Vec<Value>,
    proposal_audit: Option<Value>,
}
impl Proof {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn begin(
        store: &Store,
        db: &rusqlite::Connection,
        receiver_root: &Path,
        handler: &DeviceHandler,
        reader: &Scope,
        scope: &BuildScope,
        proposal: &Value,
        authority: &OperatorAuthority,
        boundary: &Arc<CrashBoundary>,
    ) -> Self {
        let native =
            cartpole_rejection::native_evaluation(store, db, scope, proposal, authority, "gridbot");
        let receiver = rusqlite::Connection::open(receiver_root.join("device.db")).unwrap();
        let basis = handler
            .installed_patch_basis(&scope.coglet, reader)
            .await
            .unwrap();
        assert_eq!(Some(basis.tree()), scope.base.as_deref());
        Self {
            native,
            basis: cartpole_rejection::basis_value(&basis),
            receiver: admission_atomic::custody(&receiver),
            requests: boundary.requests.lock().unwrap().clone(),
            proposal_audit: None,
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn admission_cut(
        &mut self,
        db: &rusqlite::Connection,
        receiver_root: &Path,
        handler: &DeviceHandler,
        reader: &Scope,
        scope: &BuildScope,
        proposal: &Value,
        proposed: &Value,
        boundary: &Arc<CrashBoundary>,
    ) {
        assert_eq!(proposed["ok"], true);
        let state: (String, Option<String>, Option<String>, String) = db
            .query_row(
                "SELECT generation,live_commit,proposal,state FROM promotion_state WHERE target=?1",
                [&scope.coglet],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            state.0,
            self.basis["applied_generation"]
                .as_u64()
                .unwrap()
                .to_string()
        );
        assert_eq!(state.1, scope.base);
        assert_eq!(
            state.2.as_deref(),
            proposed["result"]["proposal_id"].as_str()
        );
        assert_eq!(state.3, "proposed");
        let raw: String = db.query_row(
            "SELECT record FROM audit WHERE json_extract(record,'$.correlation_id')=?1 AND json_extract(record,'$.operation')='propose'",
            [proposal["correlation_id"].as_str().unwrap()], |r|r.get(0)).unwrap();
        let audit: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(audit["phase"], "admitted");
        assert_eq!(audit["policy_revision"], scope.policy_revision);
        assert_eq!(audit["before_commit"], self.basis["applied"]["commit"]);
        assert_eq!(audit["after_commit"], self.basis["applied"]["commit"]);
        let (input, response): (Vec<u8>, Vec<u8>) = db
            .query_row(
                "SELECT input,response FROM promotion_receipts WHERE target=?1 AND id=?2",
                rusqlite::params![scope.coglet, proposal["correlation_id"].as_str().unwrap()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(input, coglet_proto::wire::encode(proposal).unwrap());
        assert_eq!(response, coglet_proto::wire::encode(proposed).unwrap());
        let reservations: i64 = db
            .query_row(
                "SELECT count(*) FROM promotion_signing_reservations",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reservations, 0);
        self.receiver_unchanged(receiver_root, handler, reader, &scope.coglet, boundary)
            .await;
        self.proposal_audit = Some(audit);
    }
    pub(super) async fn receiver_unchanged(
        &self,
        receiver_root: &Path,
        handler: &DeviceHandler,
        reader: &Scope,
        target: &str,
        boundary: &Arc<CrashBoundary>,
    ) {
        let receiver = rusqlite::Connection::open(receiver_root.join("device.db")).unwrap();
        assert!(
            admission_atomic::custody(&receiver) == self.receiver,
            "proposal/reservation cannot move actual receiver SQL"
        );
        assert_eq!(
            cartpole_rejection::basis_value(
                &handler.installed_patch_basis(target, reader).await.unwrap()
            ),
            self.basis
        );
        assert_eq!(
            *boundary.requests.lock().unwrap(),
            self.requests,
            "no dispatch before boundary"
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn applied(
        self,
        receiver_root: &Path,
        scope: &BuildScope,
        files: &BTreeMap<String, String>,
        current: &InstalledPatchBasis,
        receipt: &Value,
        operation: &str,
        artifact: &coglet_hub::build::Artifact,
        uid: u32,
    ) {
        assert!(
            self.proposal_audit.is_some(),
            "proposal cut actually observed"
        );
        assert_eq!(current.files(), files);
        assert_eq!(current.tree(), scope.candidate);
        assert!(current.applied_generation() > self.basis["applied_generation"].as_u64().unwrap());
        assert_eq!(
            artifact.reproduction["native_evaluation"],
            self.native["report"]["evidence_ref"]
        );
        assert_eq!(current.applied()["receipt"], receipt["result"]);
        let attested = AppliedClient::new(AppliedBinding {
            socket: receiver_root.join("producer"),
            producer_uid: uid,
            principal: "m3-consumer".into(),
            actor: current.reader().actor.clone(),
            target: scope.coglet.clone(),
            ticket: current.reader().ticket.clone(),
            generation: current.applied_generation(),
            commit: scope.candidate.clone(),
            executable_sha256: scope.wasm_sha256.clone(),
            router: current.router().into(),
        })
        .unwrap()
        .attest()
        .await
        .unwrap();
        assert_eq!(attested.result(), current.applied());
        if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
            let directory = std::path::PathBuf::from(evidence).join("gridbot");
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("joined-promotion.json"), serde_json::to_vec(&json!({
                "gate":"gridbot_candidate_promotes_after_native_evaluation", "native":self.native,
                "before":self.basis,"proposal_audit":self.proposal_audit,
                "after":cartpole_rejection::basis_value(current),"receiver_receipt":receipt,
                "attested":attested.result(),"operation":operation,
                "limitation":"native sandbox/replay and trusted-local installed activation; not healthy probation, remote Git publication, other gates, Mac proof or freeze"})).unwrap()).unwrap();
        }
        eprintln!(
            "joined Gridbot promotion: authentic native world/replay, proposal and reservation cuts leave receiver unchanged, exact installed code/native evidence and matching receiver/producer receipt"
        );
    }
}
