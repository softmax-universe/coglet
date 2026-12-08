//! Bounded trusted-local join: actual Factory Wasm result -> original Operator.
//! No draft ticket router operations, paid worker, or production signing claim.
#![allow(dead_code, unused_imports)]
include!("../../../coglet-runtime/tests/support/factory_database.rs");
#[path = "../../../coglet-runtime/tests/factory_tickets/mod.rs"]
mod driver;

pub struct TicketRun {
    factory: driver::TicketFactory,
    pub id: String,
}
impl TicketRun {
    pub fn submit(target: &str, base: &str, successor: bool) -> Self {
        let mut factory = driver::TicketFactory::new();
        let id = if successor { "f2" } else { "f1" }.repeat(16);
        let result = factory.command(&id, json!({"op":"submit","request":{
            "target":target,"base":base,"goal":"bounded native toy self-edit","expires_at":60_000}}));
        assert_eq!(result["state"], "queued");
        assert_eq!(
            factory.command(&id, json!({"op":"building"}))["state"],
            "building"
        );
        Self { factory, id }
    }
    pub fn trial(&mut self) {
        assert_eq!(
            self.factory.command(&self.id, json!({"op":"trial"}))["state"],
            "gate_running"
        );
    }
    pub fn finish(&mut self, proposal: &Value) {
        let completion = json!({"candidate":proposal["candidate"],
            "proposal_sha256":super::super::hash(&coglet_proto::wire::encode(proposal).unwrap()),
            "reports_sha256":super::super::hash(&coglet_proto::wire::encode(&proposal["gates"]).unwrap())});
        // command() returns an exact post-COMMIT read of this ticket. A second
        // guest wake would only repeat that already-authenticated result read.
        let readback = self
            .factory
            .command(&self.id, json!({"op":"done","completion":completion}));
        assert_eq!(readback["state"], "done");
        assert_eq!(readback["completion"], completion);
    }
}
