//! Component-only tests of the exact pre-signer authorization fence. Real
//! signed registration/grants and Store; callback work is synthetic, not a
//! native restore, receiver wait, retained LKG or production state decision.
use super::*;
use crate::{Registration, Store};
use coglet_proto::{authority::Grant, signing, transport::OperationHandler};
use iroh::SecretKey;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[derive(Default)]
struct AuthorityFixture {
    revision: AtomicUsize,
    calls: AtomicUsize,
}
impl super::super::GateAuthority for AuthorityFixture {
    fn verify(&self, _: &super::super::GateReport, _: &GateBinding) -> Result<()> {
        Err(Error::Denied)
    }
}
impl PromotionAuthority for AuthorityFixture {
    fn now_ms(&self) -> Result<u64> {
        Ok(1)
    }
    fn authorize(&self, _: &PromotionCaller, _: &str, op: &str) -> Result<String> {
        assert_eq!(op, "rollback");
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.revision.load(Ordering::SeqCst) {
            0 => Ok("original".into()),
            1 => Ok("replacement".into()),
            _ => Err(Error::Denied),
        }
    }
    fn built_candidate(&self, _: &GateBinding) -> Result<BuiltCandidate> {
        Err(Error::Denied)
    }
    fn approval(&self, _: &PromotionCaller, _: &GateBinding, _: &str, _: &str) -> Result<()> {
        Err(Error::Denied)
    }
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> Result<()> {
        Err(Error::Denied)
    }
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        _: &BTreeMap<String, String>,
    ) -> Result<()> {
        Err(Error::Denied)
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &super::super::TicketLink,
        _: &Value,
        _: &BuiltCandidate,
    ) -> Result<super::super::TicketRules> {
        Err(Error::Denied)
    }
}

async fn registration(
    root: &std::path::Path,
) -> (Kernel, iroh::EndpointId, iroh::EndpointId, String) {
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let key = SecretKey::generate();
    let target = format!("coglet:{}", key.public());
    let k = Kernel::open(root, hub, Arc::new(|| Some(10))).unwrap();
    k.open_window(std::time::Duration::from_secs(30))
        .await
        .unwrap();
    let invite = k
        .invite(
            device,
            std::time::Duration::from_secs(30),
            vec![Grant {
                method: "manage.patch".into(),
                target: Some(target.clone()),
                expires: 1000,
                generation: 3,
            }],
        )
        .await
        .unwrap();
    let reply = k
        .handle(
            coglet_proto::transport::RequestContext {
                invocation: Arc::new(()),
                peer: device,
                local: hub,
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            },
            json!({"method":"hub.enroll","target":null,"timeout_ms":1000,
        "correlation_id":"11".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}}),
        )
        .await;
    assert_eq!(reply["type"], "reply", "{reply}");
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),
        "device":device.to_string(),"generation":9,"expires":1000,"methods":["manage.patch"]});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    k.register(Registration { coglet: target.clone(), device: device.to_string(), grant_generation: 3,
        delegation: json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
        events: vec![], actions: vec![],
    }).await.unwrap();
    (k, hub, device, target)
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    None,
    Expiry,
    Revision,
    Revoked,
    Regressed,
    Uncertain,
    RecoveredRegression,
    Ticket,
}

async fn proof(fault: Fault) {
    let dir = tempfile::tempdir().unwrap();
    let (_kernel, hub, device, target) = registration(dir.path()).await;
    let mut store = Store::open(dir.path().join("kernel.db")).unwrap();
    let op = "ab".repeat(16);
    // Explicit synthetic PREEXISTING signing claim; not a restore reservation.
    store
        .db
        .execute(
            "INSERT INTO promotion_dispatch_signing_v1 VALUES(?1)",
            [&op],
        )
        .unwrap();
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let count = |table: &str| {
        tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let before = (
        count("promotion_dispatch_signing_v1"),
        count("promotion_restore_signed_v1"),
        count("promotion_dispatch_attempts"),
    );
    let authority = AuthorityFixture::default();
    let now = AtomicU64::new(10);
    let clock = || match now.load(Ordering::SeqCst) {
        u64::MAX => None,
        n => Some(n),
    };
    let e = Eligibility {
        target: &target,
        operation: &op,
        device,
        authority: &authority,
        hub,
        clock: &clock,
    };
    let caller = PromotionCaller {
        actor: format!("hub:{hub}"),
        ticket: Some(super::super::TicketLink {
            ticket_id: "bc".repeat(16),
            revision: 1,
            evidence_ref: "fixture:ticket".into(),
        }),
    };
    let mut work_calls = 0;
    let result = with_current_authorization(&e, &tx, &caller, |checked, _| {
        work_calls += 1;
        match fault {
            Fault::None => now.store(11, Ordering::SeqCst),
            Fault::Expiry => now.store(1000, Ordering::SeqCst),
            Fault::Revision => authority.revision.store(1, Ordering::SeqCst),
            Fault::Revoked => authority.revision.store(2, Ordering::SeqCst),
            Fault::Regressed => now.store(9, Ordering::SeqCst),
            Fault::Uncertain => now.store(u64::MAX, Ordering::SeqCst),
            Fault::RecoveredRegression => {
                now.store(9, Ordering::SeqCst);
                assert!((checked.clock)().is_none());
                now.store(11, Ordering::SeqCst);
            }
            Fault::Ticket => {
                tx.execute(
                    "INSERT INTO ended_tickets(actor,ticket) VALUES(?1,?2)",
                    params![caller.actor, caller.ticket.as_ref().unwrap().ticket_id],
                )?;
            }
        }
        Ok(())
    });
    let permitted_to_invoke = usize::from(result.is_ok());
    assert_eq!(work_calls, 1, "{fault:?}");
    assert_eq!(
        permitted_to_invoke,
        usize::from(matches!(fault, Fault::None)),
        "{fault:?}: {result:?}"
    );
    if !matches!(fault, Fault::None) {
        assert!(
            matches!(result, Err(Error::Denied)),
            "{fault:?}: {result:?}"
        );
    }
    assert_eq!(
        before,
        (
            count("promotion_dispatch_signing_v1"),
            count("promotion_restore_signed_v1"),
            count("promotion_dispatch_attempts")
        ),
        "{fault:?}"
    );
    // This tests the exact guard used before prepare(), not an invoked signer or
    // native restore. No signature/transport can be claimed from this fixture.
}

#[tokio::test]
async fn restore_callback_fence_checks_expiry_before_signer() {
    proof(Fault::Expiry).await;
}
#[tokio::test]
async fn restore_callback_fence_checks_revision_and_revocation_before_signer() {
    proof(Fault::Revision).await;
    proof(Fault::Revoked).await;
}
#[tokio::test]
async fn restore_callback_fence_tracks_clock_across_all_callbacks() {
    proof(Fault::Regressed).await;
    proof(Fault::Uncertain).await;
    proof(Fault::RecoveredRegression).await;
}
#[tokio::test]
async fn restore_callback_fence_checks_ticket_after_callbacks() {
    proof(Fault::Ticket).await;
}
#[tokio::test]
async fn restore_callback_fence_accepts_unchanged_authorization() {
    proof(Fault::None).await;
}
