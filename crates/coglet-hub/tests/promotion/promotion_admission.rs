//! Fixture authorities prove local storage admission, never native qualification.
#[path = "baseline.rs"]
mod baseline;
#[path = "dispatch_check.rs"]
mod dispatch_check;
#[path = "fixture.rs"]
mod fixture;
use fixture::*;
#[path = "signing_reservations.rs"]
mod signing_reservations;
use coglet_hub::kernel::promotion::BoundaryIntent;
use coglet_hub::kernel::promotion::{
    BuiltCandidate, GateAuthority, GateBinding, GateReport, PromotionAuthority, PromotionCaller,
    TicketLink,
};
use coglet_hub::{Kernel, Registration};
use coglet_proto::manage_patch::{Patch, code_tree_hash};
use coglet_proto::{
    authority::Grant,
    signing,
    transport::{OperationHandler, RequestContext},
    wire,
};
use iroh::{EndpointId, SecretKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::{sync::Arc, time::Duration};

fn ticket_caller() -> PromotionCaller {
    let mut c = caller();
    c.ticket = Some(TicketLink {
        ticket_id: "e".repeat(32),
        revision: 1,
        evidence_ref: "artifact:done".into(),
    });
    c
}

fn fixture_executable_policy(files: &BTreeMap<String, String>) -> coglet_hub::Result<()> {
    // Exact fixture allowlist only: this is not a production ABI policy.
    if files == &fixture_files() {
        Ok(())
    } else {
        Err(coglet_hub::Error::Invalid)
    }
}

async fn setup_dispatch(root: &std::path::Path) -> (Kernel, EndpointId, String, SecretKey) {
    let device = SecretKey::generate();
    let (kernel, hub, target) = setup_with_device(
        root,
        &SecretKey::generate(),
        &["manage.patch"],
        device.public(),
    )
    .await;
    (kernel, hub, target, device)
}

async fn connect_dispatch(
    k: &Kernel,
    device_key: SecretKey,
) -> (
    iroh::Endpoint,
    coglet_mock::lifecycle::LifecyclePeer,
    coglet_proto::transport::Session,
) {
    use coglet_mock::lifecycle::LifecyclePeer;
    let router = LifecyclePeer::bind(SecretKey::from_bytes(&[42; 32]))
        .await
        .unwrap();
    let device = LifecyclePeer::bind(device_key).await.unwrap();
    // These tests need the real sender, router custody, and a negotiated
    // Session. The receiver intentionally refuses all promotion effects.
    let (peer, device, hub) = LifecyclePeer::connect(device, &router, Arc::new(k.clone()))
        .await
        .unwrap();
    tokio::spawn(hub.clone().serve(Arc::new(k.clone())));
    let reply = device
        .request(
            json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
        "correlation_id":"44".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":null}}),
        )
        .await
        .unwrap();
    assert_eq!(reply["type"], "reply", "{reply}");
    (router, peer, hub)
}

fn unsigned_operation(db: &rusqlite::Connection) -> String {
    db.query_row(
        "SELECT operation_id FROM promotion_unsigned_intents_v1",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn fixture_intent(b: &GateBinding, g: u64) -> BoundaryIntent {
    let key = SecretKey::from_bytes(&[42; 32]);
    let mut value = json!({"revision":b.candidate,"generation":g,
        "files":fixture_files().into_iter().map(|(path,bytes)|json!({"path":path,"bytes":bytes})).collect::<Vec<_>>(),
        "signature":"0".repeat(128)});
    if let Some(base) = &b.base {
        value["base"] = json!(base);
    }
    sign_fixture(&mut value, &key, &b.coglet);
    let patch = wire::encode(&value).unwrap();
    BoundaryIntent {
        sha256: hex::encode(Sha256::digest(&patch)),
        patch,
        base_files: BTreeMap::new(),
    }
}
fn sign_fixture(value: &mut Value, key: &SecretKey, target: &str) {
    let patch = Patch::from_value(value.clone()).unwrap();
    let signature = key.sign(&patch.preimage(&key.public().to_string(), target).unwrap());
    value["signature"] = json!(hex::encode(signature.to_bytes()));
}

// Included behavior groups retain fully qualified test names and share fixtures.
include!("promotion_admission/requests.rs");
include!("promotion_admission/authority.rs");
include!("promotion_admission/cas.rs");
include!("promotion_admission/artifacts.rs");
include!("promotion_admission/atomicity.rs");
include!("promotion_admission/revocation.rs");
