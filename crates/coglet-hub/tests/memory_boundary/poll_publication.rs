//! Memory-only actual-syscall components. NOT installed private Work/provider proof.
use super::*;
use coglet_hub::{Error, memory_boundary::PollError};
use std::{
    cell::Cell,
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc,
    task::Poll,
};

fn admitted() -> (Fixture, Intent) {
    let mut f = Fixture::new();
    f.configured();
    let i = f.intent();
    f.store.memory_admit(&f.witness, &i, Some(11)).unwrap();
    (f, i)
}

// Fill the REAL nonblocking socket, not a future that merely yields Pending.
fn backpressure(sender: &mut UnixStream) -> usize {
    sender.set_nonblocking(true).unwrap();
    let mut sent = 0;
    loop {
        assert!(sent < 8 * 1024 * 1024, "bounded backpressure fixture");
        match sender.write(&[0x55; 4096]) {
            Ok(n) => {
                assert!(n > 0);
                sent += n;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return sent,
            Err(e) => panic!("socket fixture write: {e}"),
        }
    }
}
fn discard_padding(peer: &mut UnixStream, n: usize) {
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut padding = vec![0; n];
    peer.read_exact(&mut padding).unwrap();
    assert!(padding.iter().all(|b| *b == 0x55));
}
fn would_block(result: std::io::Result<usize>) {
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn memory_poll_real_wouldblock_wake_reauthorizes_before_any_post_revoke_byte() {
    let (mut f, i) = admitted();
    let (mut sender, mut peer) = UnixStream::pair().unwrap();
    let padding = backpressure(&mut sender);
    let first = f
        .store
        .memory_poll_publication(
            &f.witness,
            &i,
            || Some(12),
            || sender.write(b"private-synthetic-result"),
        )
        .unwrap();
    would_block(first);
    // The first successful fence did not cache permission across the readiness wait.
    let mut other = f.second();
    other
        .memory_revoke_grant(&f.access, u64::MAX - 3, Some(13))
        .unwrap();
    discard_padding(&mut peer, padding);
    let calls = Cell::new(0);
    let result = f.store.memory_poll_publication(
        &f.witness,
        &i,
        || Some(14),
        || {
            calls.set(calls.get() + 1);
            sender.write(b"private-synthetic-result")
        },
    );
    drop(sender);
    let mut post_cut = Vec::new();
    peer.read_to_end(&mut post_cut).unwrap();
    assert!(
        post_cut.is_empty(),
        "actual post-revoke bytes: {}; callbacks: {}",
        post_cut.len(),
        calls.get()
    );
    assert!(matches!(result, Err(PollError::NotPolled(Error::Denied))));
    assert_eq!(
        calls.get(),
        0,
        "fresh policy must refuse BEFORE the syscall"
    );
    assert!(
        other
            .memory_poll_publication(&f.witness, &i, || Some(15), || panic!("reopen callback"))
            .is_err()
    );
}

#[test]
fn memory_poll_real_pending_positive_and_clock_highwater_survives_reopen() {
    let (mut f, i) = admitted();
    let (mut sender, mut peer) = UnixStream::pair().unwrap();
    let padding = backpressure(&mut sender);
    would_block(
        f.store
            .memory_poll_publication(&f.witness, &i, || Some(20), || sender.write(b"result"))
            .unwrap(),
    );
    let mut reopened = f.second();
    assert!(
        reopened
            .memory_poll_publication(&f.witness, &i, || Some(19), || panic!("rollback callback"))
            .is_err()
    );
    discard_padding(&mut peer, padding);
    assert_eq!(
        f.store
            .memory_poll_publication(&f.witness, &i, || Some(21), || sender.write(b"result"))
            .unwrap()
            .unwrap(),
        6
    );
    let mut bytes = [0; 6];
    peer.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"result");
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT high FROM scoped_memory_clock", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "21"
    );
}

#[test]
fn memory_poll_full_union_checks_nonselected_source_and_independent_purpose() {
    let mut f = Fixture::new();
    f.configured();
    let mut extra = f.access.clone();
    extra.source.source = "synthetic-other-source".into();
    f.store.memory_bind_source(&extra.source).unwrap();
    f.store.memory_provision_grant(&extra, Some(11)).unwrap();
    f.store
        .memory_append_dependencies(
            &f.witness,
            &Purpose::Query,
            std::slice::from_ref(&extra.source),
            Some(11),
        )
        .unwrap();
    let query = f.intent();
    f.store.memory_admit(&f.witness, &query, Some(11)).unwrap();
    let provider_purpose = Purpose::ProviderDisclosure {
        provider: "synthetic-provider".into(),
    };
    let mut provider = query.clone();
    provider.id = "ac".repeat(16);
    provider.purpose = provider_purpose.clone();
    // Query, or Write on both sources, cannot authorize provider disclosure.
    for g in [&f.access, &extra] {
        let mut write = g.clone();
        write.purpose = Purpose::Write;
        f.store.memory_provision_grant(&write, Some(12)).unwrap();
    }
    assert!(
        f.store
            .memory_admit(&f.witness, &provider, Some(12))
            .is_err()
    );
    let mut selected_provider = f.access.clone();
    selected_provider.purpose = provider_purpose.clone();
    f.store
        .memory_provision_grant(&selected_provider, Some(12))
        .unwrap();
    assert!(
        f.store
            .memory_admit(&f.witness, &provider, Some(12))
            .is_err(),
        "provider authority on only selected source is insufficient"
    );
    let mut other_provider = extra.clone();
    other_provider.purpose = provider_purpose;
    f.store
        .memory_provision_grant(&other_provider, Some(12))
        .unwrap();
    f.store
        .memory_admit(&f.witness, &provider, Some(12))
        .unwrap();
    assert_eq!(
        f.store
            .memory_poll_publication(&f.witness, &provider, || Some(13), || 7)
            .unwrap(),
        7
    );
    let mut other = f.second();
    other
        .memory_revoke_grant(&other_provider, u64::MAX - 3, Some(14))
        .unwrap();
    assert!(
        f.store
            .memory_poll_publication(
                &f.witness,
                &provider,
                || Some(15),
                || panic!("nonselected source revoked")
            )
            .is_err()
    );
    // Purpose separation is bidirectional: provider revocation does not revoke Query.
    f.store
        .memory_poll_publication(&f.witness, &query, || Some(15), || ())
        .unwrap();
    other
        .memory_revoke_grant(&extra, u64::MAX - 3, Some(16))
        .unwrap();
    assert!(
        f.store
            .memory_poll_publication(
                &f.witness,
                &query,
                || Some(17),
                || panic!("full query union")
            )
            .is_err()
    );
}

#[test]
fn memory_poll_original_identity_deadline_and_write_never_reach_callback() {
    let (mut f, i) = admitted();
    let mut foreign = Vec::new();
    let mut changed = i.clone();
    changed.id = "ac".repeat(16);
    foreign.push(changed);
    let mut changed = i.clone();
    changed.command_digest = "ca".repeat(32);
    foreign.push(changed);
    let mut changed = i.clone();
    changed.corpus_revision = "cb".repeat(32);
    foreign.push(changed);
    let mut changed = i.clone();
    changed.deadline_unix_s += 1;
    foreign.push(changed);
    let mut changed = i.clone();
    changed.purpose = Purpose::Write;
    foreign.push(changed);
    let mut changed = i.clone();
    changed.purpose = Purpose::ProviderDisclosure {
        provider: "other".into(),
    };
    foreign.push(changed);
    for changed in foreign {
        assert!(
            f.store
                .memory_poll_publication(
                    &f.witness,
                    &changed,
                    || Some(12),
                    || panic!("foreign original callback")
                )
                .is_err()
        );
    }
    for now in [None, Some(10), Some(100)] {
        assert!(
            f.store
                .memory_poll_publication(
                    &f.witness,
                    &i,
                    || now,
                    || panic!("invalid clock callback")
                )
                .is_err()
        );
    }
    let actor = f.witness.scope.actor.clone();
    f.witness.scope.actor = format!("hub:{}", SecretKey::generate().public());
    assert!(
        f.store
            .memory_poll_publication(
                &f.witness,
                &i,
                || Some(12),
                || panic!("foreign actor callback")
            )
            .is_err()
    );
    f.witness.scope.actor = actor;
    let generation = f.witness.delegation_generation;
    f.witness.delegation_generation -= 1;
    assert!(
        f.store
            .memory_poll_publication(
                &f.witness,
                &i,
                || Some(12),
                || panic!("foreign delegation callback")
            )
            .is_err()
    );
    f.witness.delegation_generation = generation;
    f.store
        .memory_poll_publication(&f.witness, &i, || Some(12), || ())
        .unwrap();
}

#[test]
fn memory_poll_post_callback_expiry_is_uncertain_not_a_safe_resend() {
    let (mut f, i) = admitted();
    let (mut sender, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let now = Cell::new(12);
    let calls = Cell::new(0);
    let result = f.store.memory_poll_publication(
        &f.witness,
        &i,
        || Some(now.get()),
        || {
            calls.set(calls.get() + 1);
            let written = sender.write(b"already-effective").unwrap();
            assert_eq!(written, 17);
            now.set(100);
            written
        },
    );
    assert!(matches!(result, Err(PollError::Uncertain(Error::Denied))));
    assert_eq!(calls.get(), 1);
    let mut bytes = [0; 17];
    peer.read_exact(&mut bytes).unwrap();
    assert_eq!(
        &bytes, b"already-effective",
        "the final refusal cannot retract earlier bytes"
    );
    // Owner must retain ambiguity and retire; this primitive creates NO new ID,
    // receipt or automatic retry. Current expired authority cannot send again.
    assert!(
        f.store
            .memory_poll_publication(&f.witness, &i, || Some(100), || panic!("expired resend"))
            .is_err()
    );
}

#[test]
fn memory_poll_audit_failure_does_not_return_result_or_claim_bytes_undone() {
    let (mut f, i) = admitted();
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER inject_poll_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let (mut sender, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let result =
        f.store
            .memory_poll_publication(&f.witness, &i, || Some(12), || sender.write(b"ambiguous"));
    assert!(matches!(
        result,
        Err(PollError::Uncertain(Error::Storage(_)))
    ));
    let mut bytes = [0; 9];
    peer.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"ambiguous");
    assert_eq!(
        db.query_row("SELECT high FROM scoped_memory_clock", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "11",
        "failed outer transaction did not commit its metadata"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM scoped_memory_intents", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1,
        "original intent retained, no replacement admission"
    );
}

#[test]
fn memory_poll_post_callback_missing_or_backward_time_is_typed_uncertain() {
    for final_time in [None, Some(11)] {
        let (mut f, i) = admitted();
        let now = Cell::new(Some(12));
        let calls = Cell::new(0);
        let result = f.store.memory_poll_publication(
            &f.witness,
            &i,
            || now.get(),
            || {
                calls.set(calls.get() + 1);
                now.set(final_time);
            },
        );
        assert!(matches!(result, Err(PollError::Uncertain(Error::Denied))));
        assert_eq!(calls.get(), 1);
    }
}

#[test]
fn memory_poll_precheck_storage_failure_is_typed_not_polled() {
    let (mut f, i) = admitted();
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    db.execute_batch("ALTER TABLE proto_scopes RENAME TO unavailable_scopes")
        .unwrap();
    assert!(matches!(
        f.store.memory_poll_publication(
            &f.witness,
            &i,
            || Some(12),
            || panic!("storage unavailable before callback")
        ),
        Err(PollError::NotPolled(Error::Authority(
            coglet_proto::authority::AuthorityError::Storage
        )))
    ));
}

thread_local! { static BUSY: std::cell::RefCell<Option<mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) }; }
fn busy(attempt: i32) -> bool {
    BUSY.with(|v| {
        if let Some(sender) = v.borrow().as_ref() {
            let _ = sender.send(());
        }
    });
    std::thread::sleep(Duration::from_millis(1));
    attempt < 3000
}

#[test]
fn memory_poll_independent_raw_revoke_waits_for_actual_callback_writer_release() {
    let (mut f, i) = admitted();
    let path = f.root.path().join("kernel.db");
    let mut access = f.access.clone();
    access.generation = u64::MAX - 3;
    access.expires_unix_s = 0;
    let (blocked, blocked_rx) = mpsc::channel();
    let (done, done_rx) = mpsc::channel();
    let (start, start_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        start_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        BUSY.with(|v| *v.borrow_mut() = Some(blocked));
        // Exact independent raw invalidator, not a second thread borrowing the
        // Store mutex. The busy callback proves its actual writer acquisition
        // is contending while the publication callback still owns that writer.
        let mut db = rusqlite::Connection::open(path).unwrap();
        db.busy_handler(Some(busy)).unwrap();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let key =
            serde_json::to_string(&json!([access.source, access.actor, access.purpose])).unwrap();
        let body = serde_json::to_string(&access).unwrap();
        assert_eq!(
            tx.execute(
                "INSERT INTO scoped_memory_grant_history VALUES(?1,?2,?3)",
                rusqlite::params![key, access.generation.to_string(), body]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            tx.execute(
                "UPDATE scoped_memory_grants SET generation=?2,body=?3 WHERE key=?1",
                rusqlite::params![key, access.generation.to_string(), body]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            tx.execute("UPDATE scoped_memory_clock SET high='13' WHERE id=1", [])
                .unwrap(),
            1
        );
        tx.commit().unwrap();
        done.send(()).unwrap();
    });
    let pending: Poll<()> = f
        .store
        .memory_poll_publication(
            &f.witness,
            &i,
            || Some(12),
            || {
                start.send(()).unwrap();
                blocked_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
                Poll::Pending
            },
        )
        .unwrap();
    assert!(pending.is_pending());
    done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    handle.join().unwrap();
    assert!(
        f.store
            .memory_poll_publication(
                &f.witness,
                &i,
                || Some(14),
                || panic!("after actual revoke")
            )
            .is_err()
    );
}
