//! Bounded trusted-local join: actual Factory Wasm result -> original Operator.
//! Uses the product protected completion issuer; ingress provisioning is test-only.
#![allow(dead_code, unused_imports)]
include!("../../../coglet-runtime/tests/support/factory_database.rs");
#[path = "../../../coglet-runtime/tests/factory_tickets/mod.rs"]
pub(super) mod driver;
#[path = "factory_transport.rs"]
mod transport_tests;

pub struct TicketRun {
    factory: driver::TicketFactory,
    pub id: String,
    issuer: coglet_hub::build::operator::FactoryCompletionIssuer,
}
impl TicketRun {
    fn command(factory: &mut driver::TicketFactory, ticket: &str, command: Value) -> Value {
        Self::try_command(factory, ticket, command).unwrap()
    }
    fn try_command(
        factory: &mut driver::TicketFactory,
        ticket: &str,
        command: Value,
    ) -> coglet_hub::Result<Value> {
        let (manifest, code) = factory.deployment();
        let deployment = coglet_hub::build::operator::FactoryDeployment {
            manifest,
            code,
            source: factory.owner.clone(),
        };
        factory.host(|runtime, db, catalog, grants| {
            coglet_hub::build::operator::LocalFactoryGuest {
                runtime,
                db,
                catalog,
                grants,
                deployment: &deployment,
                engine: &Wamr::interpreter().allow_db(),
                inbox_actor: &format!("hub:{}", "a".repeat(64)),
                runtime_bytes: 32 * 1024 * 1024,
                stack_bytes: 65_536,
            }
            .command(ticket, &command)
        })
    }
    pub fn submit(target: &str, base: &str, successor: bool) -> Self {
        let mut factory = driver::TicketFactory::new();
        let id = if successor { "f2" } else { "f1" }.repeat(16);
        let request = json!({"target":target,"base":base,"goal":"bounded native toy self-edit","expires_at":60_000});
        let (manifest, code) = factory.deployment();
        let issuer = coglet_hub::build::operator::FactoryCompletionIssuer::new(
            ed25519_dalek::SigningKey::from_bytes(&[67; 32]),
            coglet_hub::build::operator::FactoryDeployment {
                manifest,
                code,
                source: factory.owner.clone(),
            },
            coglet_hub::kernel::promotion::TicketLink {
                ticket_id: id.clone(),
                revision: 1,
                evidence_ref: "factory:native-completion".into(),
            },
            &request,
            serde_json::from_value(
                json!([{"kind":"journal_replay","suite":"native-replay-v1","max_age_ms":10000}]),
            )
            .unwrap(),
            true,
        )
        .unwrap();
        let result = Self::command(&mut factory, &id, json!({"op":"submit","request":request}));
        assert_eq!(result["state"], "queued");
        assert_eq!(
            Self::command(&mut factory, &id, json!({"op":"building"}))["state"],
            "building"
        );
        Self {
            factory,
            id,
            issuer,
        }
    }
    pub fn trial(&mut self) {
        assert_eq!(
            Self::command(&mut self.factory, &self.id, json!({"op":"trial"}))["state"],
            "gate_running"
        );
    }
    pub fn finish(
        &mut self,
        proposal: &Value,
        pending: coglet_hub::build::operator::PendingFactoryEvaluation,
    ) -> (coglet_hub::build::operator::OperatorAuthority, Vec<u8>) {
        let completion = json!({"candidate":proposal["candidate"],
            "proposal_sha256":super::super::hash(&coglet_proto::wire::encode(proposal).unwrap()),
            "reports_sha256":super::super::hash(&coglet_proto::wire::encode(&proposal["gates"]).unwrap())});
        // command() returns an exact post-COMMIT read of this ticket. A second
        // guest wake would only repeat that already-authenticated result read.
        let readback = Self::command(
            &mut self.factory,
            &self.id,
            json!({"op":"done","completion":completion}),
        );
        assert_eq!(readback["state"], "done");
        assert_eq!(readback["completion"], completion);
        self.factory
            .committed(|runtime, db| self.issuer.complete(pending, proposal, runtime, db))
            .unwrap()
    }
}

#[test]
fn factory_local_transport_reads_current_state_and_reconciles_original_receipt() {
    let mut guest = driver::TicketFactory::new();
    let ticket = "f3".repeat(16);
    let command =
        |guest: &mut driver::TicketFactory, value| TicketRun::command(guest, &ticket, value);
    command(
        &mut guest,
        json!({"op":"submit","request":{"target":C,"base":"a".repeat(64),"goal":"transport regression","expires_at":1000}}),
    );
    assert_eq!(
        command(&mut guest, json!({"op":"result"}))["state"],
        "queued"
    );
    command(&mut guest, json!({"op":"building"}));
    command(&mut guest, json!({"op":"trial"}));
    let done = json!({"op":"done","completion":{"candidate":"b".repeat(64),"proposal_sha256":"c".repeat(64),"reports_sha256":"d".repeat(64)}});
    let original = command(&mut guest, done.clone());
    assert_eq!(command(&mut guest, json!({"op":"result"}))["state"], "done");
    let (manifest, code) = guest.deployment();
    guest.host(|runtime, db, _, _| {
        let (trace, now, _) = runtime
            .database_application_inbox(db, &manifest, &code)
            .unwrap();
        runtime
            .seal_boundary(
                &trace,
                now,
                &[json!({
                    "actor":format!("hub:{}","a".repeat(64)),"audit_id":"fb".repeat(16),
                    "ticket":null,"method":"manage.write","target":manifest["id"],
                    "path":"/data/transport-probe","before":null,"after":"31"
                })],
            )
            .unwrap();
        runtime.start_segment(&json!("fa".repeat(16))).unwrap();
    });
    let before = guest.committed(|runtime, _| runtime.records().len());
    assert_eq!(command(&mut guest, done), original);
    assert_eq!(
        guest.committed(|runtime, _| runtime.records().len()),
        before,
        "receipt-only retry after another segment must not enter guest"
    );
}
