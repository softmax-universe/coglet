use super::*;

#[test]
fn sequential_retirement_cannot_exceed_permanent_publication_capacity() {
    let f = Fixture::new();
    for _ in 0..MAX_RETAINED_PUBLICATIONS {
        drop(f.register()); // real independent registration/last-drop commits
    }
    assert!(matches!(
        f.authority
            .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(())),
        Err(AuthorityError::ResourceExhausted)
    ));
    let db = Connection::open(f.root.join("authority.db")).unwrap();
    let (retained, active): (i64, i64) = db
        .query_row(
            "SELECT count(*),coalesce(sum(active),0) FROM proto_publications",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((retained, active), (MAX_RETAINED_PUBLICATIONS, 0));
    // Exhaustion neither evicts identities nor changes the authenticated peer.
    assert_eq!(
        db.query_row("SELECT count(*) FROM proto_peers", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn discarded_pending_transport_registration_never_claims_retirement() {
    let f = Fixture::new();
    let registration = f
        .authority
        .register_publication_pending_transport(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
        .unwrap();
    drop(registration); // sole queued/caller result, no actual stream attachment
    let drain = f.drain();
    f.other.begin_publication_drain(&drain).unwrap();
    assert!(!f.other.publication_drain_ready(&drain).unwrap());
    assert!(f.other.revoke_peer(f.peer).is_err());
    assert!(f.finish(&drain).is_err());
    // Reopening cannot manufacture the lost reset/attachment acknowledgment.
    let reopened = Authority::open(f.root.join("authority.db")).unwrap();
    assert!(!reopened.publication_drain_ready(&drain).unwrap());
}
