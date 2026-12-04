use crate as coglet_hub;
use crate::kernel::promotion::{
    BuiltCandidate, GateAuthority, GateBinding, GateReport, PromotionAuthority, PromotionCaller,
    TicketLink,
};
use crate::{Kernel, Registration};
use coglet_proto::{
    authority::{Authority, Grant},
    manage_patch::code_tree_hash,
    signing,
    transport::{OperationHandler, RequestContext},
    wire,
};
use iroh::{EndpointId, SecretKey};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

#[path = "../../../tests/promotion/fixture.rs"]
pub(in crate::kernel) mod fixture;
use fixture::{caller, propose, request, setup};

struct RevokeWait {
    blocked: mpsc::Sender<()>,
    resume: mpsc::Receiver<bool>,
}

thread_local! {
    static REVOKE_WAIT: RefCell<Option<RevokeWait>> = const { RefCell::new(None) };
}

fn wait_for_admission(attempt: i32) -> bool {
    if attempt != 0 {
        return false;
    }
    REVOKE_WAIT.with(|wait| {
        let wait = wait.borrow();
        let wait = wait.as_ref().unwrap();
        wait.blocked.send(()).is_ok()
            && wait.resume.recv_timeout(Duration::from_secs(8)) == Ok(true)
    })
}

#[tokio::test]
async fn promotion_admission_commits_while_authority_mutex_held_by_pending_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let (original, hub, target) = setup(dir.path()).await;
    drop(original);
    let path = dir.path().join("kernel.db");
    let mut other = Connection::open(&path).unwrap();
    let device: String = other
        .query_row("SELECT device FROM proto_delegations", [], |row| row.get(0))
        .unwrap();
    let device = device.parse().unwrap();

    let (writer_entered, start_revoke) = mpsc::channel();
    let (blocked, observe_busy) = mpsc::channel();
    let (resume, release_revoke) = mpsc::channel();
    let observe_busy = Mutex::new(Some(observe_busy));
    // Admission samples from inside IMMEDIATE. Pause the first sample until
    // the separate connection has hit SQLite contention under the real mutex.
    let kernel = Kernel::open(
        dir.path(),
        hub,
        Arc::new(move || {
            if let Some(observe_busy) = observe_busy.lock().unwrap().take() {
                writer_entered.send(()).unwrap();
                observe_busy.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            Some(1)
        }),
    )
    .unwrap();
    let shared = kernel.state.lock().unwrap().authority.clone();
    let revoke = std::thread::spawn(move || {
        start_revoke.recv_timeout(Duration::from_secs(5)).unwrap();
        REVOKE_WAIT.with(|wait| {
            *wait.borrow_mut() = Some(RevokeWait {
                blocked,
                resume: release_revoke,
            });
        });
        other.busy_handler(Some(wait_for_admission)).unwrap();
        // Same Authority -> independent SQL writer order as local operator revocation.
        shared.configure_local(|_| -> crate::Result<()> {
            let tx = other.transaction_with_behavior(TransactionBehavior::Immediate)?;
            Authority::revoke_peer_in(&tx, device)?;
            tx.commit()?;
            Ok(())
        })
    });
    let input = propose(&target, "1");
    let admission = request(&kernel, caller(), &input);
    tokio::pin!(admission);
    let admitted = tokio::time::timeout(Duration::from_secs(6), &mut admission).await;
    // On timeout release the writer attempt without retrying and drain the
    // admission future, so the old inversion cannot strand the blocking pool.
    let resumed = resume.send(admitted.is_ok());
    let revoked = revoke.join().unwrap();
    if admitted.is_err() {
        let _ = admission.await;
    }
    let admitted = admitted.expect("admission waited for the Authority mutex");
    resumed.unwrap();
    assert_eq!(admitted["result"]["state"], "proposed", "{admitted}");
    revoked.unwrap();
    assert_eq!(request(&kernel, caller(), &input).await, admitted);
    assert_eq!(
        request(&kernel, caller(), &propose(&target, "2")).await["error"]["code"],
        "permission_denied"
    );
}
