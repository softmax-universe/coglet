use super::*;
mod lifecycle;
mod wire;
use std::sync::atomic::AtomicUsize;

struct Fixture {
    root: std::path::PathBuf,
    authority: Authority,
    other: Authority,
    peer: EndpointId,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "publication-{}",
            hex::encode(SecretKey::generate().to_bytes())
        ));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("authority.db");
        let authority = Authority::open(&path).unwrap();
        let other = Authority::open(&path).unwrap();
        let peer = SecretKey::generate().public();
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(
                peer,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires: u64::MAX,
                    generation: 1,
                }],
            )
            .unwrap();
        authority.enroll(peer, Some(&invite)).unwrap();
        Self {
            root,
            authority,
            other,
            peer,
        }
    }
    fn register(&self) -> Arc<DurablePublication> {
        self.authority
            .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
            .unwrap()
    }
    fn drain(&self) -> PublicationDrain {
        PublicationDrain::new(&"01".repeat(16), &"ef".repeat(32)).unwrap()
    }
    fn finish(&self, drain: &PublicationDrain) -> Result<()> {
        let mut state = self.other.0.lock().unwrap();
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Authority::complete_publication_drain_in(&tx, drain)?;
        tx.commit()?;
        Ok(())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn independent_mutation_cannot_claim_success_until_last_owner_retires() {
    let f = Fixture::new();
    let publication = f.register();
    let extra = publication.clone();
    let drain = f.drain();
    assert_eq!(f.other.revoke_peer(f.peer), Err(AuthorityError::Storage));
    f.other
        .authorize(f.peer, "hub.health", None, Some(1), 1)
        .unwrap();
    f.other.begin_publication_drain(&drain).unwrap();
    assert!(!f.other.publication_drain_ready(&drain).unwrap());
    assert!(
        f.authority
            .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
            .is_err()
    );
    assert_eq!(f.finish(&drain), Err(AuthorityError::ResourceExhausted));
    assert!(
        publication
            .with_poll(&mut || panic!("must not poll after durable deny"))
            .is_err()
    );
    drop(publication);
    assert!(!f.other.publication_drain_ready(&drain).unwrap());
    drop(extra);
    assert!(f.other.publication_drain_ready(&drain).unwrap());
    {
        let mut state = f.other.0.lock().unwrap();
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        Authority::revoke_peer_in(&tx, f.peer).unwrap();
        Authority::complete_publication_drain_in(&tx, &drain).unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        f.authority
            .authorize(f.peer, "hub.health", None, Some(1), 1),
        Err(AuthorityError::PermissionDenied)
    );
    assert!(f.finish(&drain).is_ok());
}

#[test]
fn durable_denial_exact_retry_rollback_and_retirement_failure_remain_closed() {
    let f = Fixture::new();
    let publication = f.register();
    let drain = f.drain();
    f.other.begin_publication_drain(&drain).unwrap();
    f.other.begin_publication_drain(&drain).unwrap();
    let wrong = PublicationDrain::new(&"01".repeat(16), &"fe".repeat(32)).unwrap();
    assert_eq!(
        f.other.begin_publication_drain(&wrong),
        Err(AuthorityError::PermissionDenied)
    );
    // A diagnostic read neither consumes nor retires the original registration.
    assert!(!f.other.publication_drain_ready(&drain).unwrap());
    {
        let state = f.other.0.lock().unwrap();
        state.db.execute_batch("CREATE TRIGGER fail_retirement BEFORE UPDATE ON proto_publications BEGIN SELECT RAISE(ABORT,'injected persistence failure'); END").unwrap();
    }
    drop(publication);
    let reopened = Authority::open(f.root.join("authority.db")).unwrap();
    assert!(!reopened.publication_drain_ready(&drain).unwrap());
    assert!(
        reopened
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    assert_eq!(f.finish(&drain), Err(AuthorityError::ResourceExhausted));
    // Missing owner/elapsed time/reopen do not fabricate a retirement.
}

#[test]
fn final_mutation_and_drain_completion_roll_back_together() {
    let f = Fixture::new();
    let publication = f.register();
    let drain = f.drain();
    f.other.begin_publication_drain(&drain).unwrap();
    drop(publication);
    {
        let mut state = f.other.0.lock().unwrap();
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        Authority::revoke_peer_in(&tx, f.peer).unwrap();
        Authority::complete_publication_drain_in(&tx, &drain).unwrap();
        // Simulate final receipt/audit failure by dropping the whole transaction.
    }
    f.other
        .authorize(f.peer, "hub.health", None, Some(1), 1)
        .unwrap();
    assert!(
        f.authority
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    f.finish(&drain).unwrap();
    let resumed = f.register();
    assert!(resumed.with_poll(&mut || Ok(())).is_ok());
}

#[test]
fn every_authority_table_mutation_and_replace_alias_is_interlocked() {
    let f = Fixture::new();
    let publication = f.register();
    let state = f.other.0.lock().unwrap();
    for sql in [
        format!("DELETE FROM proto_peers WHERE peer='{}'", f.peer),
        format!("INSERT OR REPLACE INTO proto_peers VALUES('{}')", f.peer),
        "UPDATE proto_grants SET generation='2'".into(),
        format!(
            "INSERT OR REPLACE INTO proto_grants VALUES('{}','hub.health','','0','2')",
            f.peer
        ),
        format!(
            "INSERT INTO proto_scopes VALUES('{}','actor:test','','hub.health','','99','1')",
            f.peer
        ),
        "INSERT INTO proto_ended_tickets VALUES('actor:test','01010101010101010101010101010101')"
            .into(),
        "INSERT INTO proto_delegations VALUES('hub','coglet','delegation','device','1','{}',1)"
            .into(),
    ] {
        assert!(
            state.db.execute(&sql, []).is_err(),
            "mutation bypassed interlock: {sql}"
        );
    }
    let id = publication.id.clone();
    for sql in [
        format!("DELETE FROM proto_publications WHERE id='{id}'"),
        format!("INSERT OR REPLACE INTO proto_publications VALUES('{id}','owner','custody',0)"),
        format!("UPDATE proto_publications SET custody='new' WHERE id='{id}'"),
    ] {
        assert!(
            state.db.execute(&sql, []).is_err(),
            "custody changed: {sql}"
        );
    }
    drop(state);
    drop(publication);
}

#[test]
fn per_poll_current_authority_refusal_is_sticky_and_never_runs_the_syscall() {
    let f = Fixture::new();
    let allowed = Arc::new(AtomicBool::new(true));
    let checks = Arc::new(AtomicUsize::new(0));
    let (a, c) = (allowed.clone(), checks.clone());
    let publication = f
        .authority
        .register_publication(&"aa".repeat(32), &"bb".repeat(32), move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            if a.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(AuthorityError::PermissionDenied)
            }
        })
        .unwrap();
    let mut polls = 0;
    publication
        .with_poll(&mut || {
            polls += 1;
            Ok(())
        })
        .unwrap();
    allowed.store(false, Ordering::SeqCst);
    assert!(
        publication
            .with_poll(&mut || {
                polls += 1;
                Ok(())
            })
            .is_err()
    );
    allowed.store(true, Ordering::SeqCst);
    assert!(
        publication
            .with_poll(&mut || {
                polls += 1;
                Ok(())
            })
            .is_err()
    );
    assert_eq!(polls, 1);
    assert_eq!(checks.load(Ordering::SeqCst), 3); // registration + successful and refused polls
}

#[test]
fn independent_writer_waits_for_actual_poll_then_can_stage_drain() {
    let f = Fixture::new();
    let publication = f.register();
    let drain = f.drain();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        publication
            .with_poll(&mut || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
        publication
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    // Direct second connection with zero busy wait proves actual writer conflict,
    // rather than a scheduler timeout that might precede mutation entry.
    {
        let state = f.other.0.lock().unwrap();
        state.db.busy_timeout(Duration::ZERO).unwrap();
    }
    assert_eq!(
        f.other.begin_publication_drain(&drain),
        Err(AuthorityError::Storage)
    );
    release_tx.send(()).unwrap();
    let publication = worker.join().unwrap();
    f.other.begin_publication_drain(&drain).unwrap();
    assert!(
        publication
            .with_poll(&mut || panic!("drain must fence wake"))
            .is_err()
    );
    drop(publication);
    f.finish(&drain).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timer_cancellation_observes_durable_deny_and_provider_loss_without_writes() {
    for provider_loss in [false, true] {
        let f = Fixture::new();
        let current = Arc::new(AtomicBool::new(true));
        let current2 = current.clone();
        let publication = f
            .authority
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), move |_| {
                if current2.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(AuthorityError::PermissionDenied)
                }
            })
            .unwrap();
        let drain = f.drain();
        if provider_loss {
            current.store(false, Ordering::SeqCst);
        } else {
            f.other.begin_publication_drain(&drain).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(2), publication.cancelled())
            .await
            .unwrap();
        assert!(
            publication
                .with_poll(&mut || panic!("cancelled publication wrote"))
                .is_err()
        );
        if provider_loss {
            f.other.begin_publication_drain(&drain).unwrap();
        }
        assert!(!f.other.publication_drain_ready(&drain).unwrap());
        drop(publication);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !f.other.publication_drain_ready(&drain).unwrap() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        f.finish(&drain).unwrap();
    }
}
