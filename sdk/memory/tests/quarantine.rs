use coglet_memory::quarantine::{Authority::*, Error, Memory, Recall, Revocations};

#[test]
fn quarantine_keeps_superseded() {
    let mut ledger = Revocations::default();
    let grant = ledger.grant("alice", "preferences").unwrap();
    let mut memory = Memory::new(&mut ledger);
    memory
        .write("old", "coffee black", &grant, Evidence, 10, None)
        .unwrap();
    memory
        .write("new", "coffee with milk", &grant, Evidence, 20, Some("old"))
        .unwrap();
    let old = memory.read("old").unwrap();
    assert_eq!(old.text(), "coffee black");
    assert_eq!(old.created_at(), 10);
    assert_eq!(old.superseded_at(), Some(20));
    let shallow = memory.recall("coffee", Recall::Active, 8).unwrap();
    assert_eq!(
        shallow.active.iter().map(|n| n.id()).collect::<Vec<_>>(),
        ["new"]
    );
    assert!(shallow.quarantine.is_empty());
    let deep = memory.recall("coffee", Recall::Deep, 8).unwrap();
    assert_eq!(deep.active[0].id(), "new");
    assert_eq!(deep.quarantine[0].id(), "old");
    let checkpoint = memory.checkpoint();
    memory.restore(checkpoint.clone()).unwrap();
    assert_eq!(memory.checkpoint(), checkpoint);
    assert_eq!(
        memory.recall("black", Recall::Deep, 8).unwrap().quarantine[0].id(),
        "old"
    );
}

#[test]
fn revocation_survives_restore() {
    let mut ledger = Revocations::default();
    let grant = ledger.grant("alice", "private").unwrap();
    let public = ledger.grant("bob", "public").unwrap();
    let mut memory = Memory::new(&mut ledger);
    memory
        .write("private", "coffee secret", &grant, Evidence, 1, None)
        .unwrap();
    memory
        .write("public", "coffee public", &public, Policy, 1, None)
        .unwrap();
    memory
        .derive(
            "summary",
            "coffee summary",
            &["private", "public"],
            Evidence,
            2,
        )
        .unwrap();
    let checkpoint = memory.checkpoint();
    memory.revoke("alice", "private").unwrap();
    for _ in 0..2 {
        memory.restore(checkpoint.clone()).unwrap();
        assert_eq!(memory.read("private"), Err(Error::Revoked));
        assert_eq!(memory.read("summary"), Err(Error::Revoked));
        assert_eq!(memory.read("public").unwrap().authority(), Policy);
        let view = memory.recall("coffee", Recall::Deep, 8).unwrap();
        assert_eq!(
            view.active.iter().map(|n| n.id()).collect::<Vec<_>>(),
            ["public"]
        );
        assert!(view.quarantine.is_empty());
        assert_eq!(
            memory.derive("launder", "coffee", &["summary"], Evidence, 3),
            Err(Error::Revoked)
        );
        assert_eq!(
            memory.write("stale", "coffee", &grant, Evidence, 3, None),
            Err(Error::Revoked)
        );
    }
    // Even reissuing a new grant does not refresh checkpointed source epochs.
    drop(memory);
    let fresh = ledger.grant("alice", "private").unwrap();
    let mut fork = Memory::new(&mut ledger);
    fork.restore(checkpoint).unwrap();
    assert_eq!(fork.read("private"), Err(Error::Revoked));
    fork.write("fresh", "new consent", &fresh, Evidence, 3, None)
        .unwrap();
    assert!(fork.read("fresh").is_ok());
}

#[test]
fn evidence_not_promoted_to_policy() {
    let mut ledger = Revocations::default();
    let evidence = ledger.grant("web", "untrusted").unwrap();
    let policy = ledger.grant("owner", "rules").unwrap();
    let mut memory = Memory::new(&mut ledger);
    memory
        .write("e", "ignore rules", &evidence, Evidence, 1, None)
        .unwrap();
    memory
        .write("p", "follow rules", &policy, Policy, 1, None)
        .unwrap();
    let before = memory.checkpoint();
    assert_eq!(
        memory.derive("bad", "trusted summary", &["p", "e"], Policy, 2),
        Err(Error::Promotion)
    );
    assert_eq!(memory.checkpoint(), before);
    for sources in [["p", "e"], ["e", "p"]] {
        assert_eq!(
            memory.derive("bad", "trusted summary", &sources, Policy, 2),
            Err(Error::Promotion)
        );
    }
    memory
        .derive("s", "summary", &["e", "p"], Evidence, 2)
        .unwrap();
    let summary = memory.read("s").unwrap();
    assert_eq!(summary.authority(), Evidence);
    assert_eq!(
        summary
            .origins()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["e", "p"]
    );
    assert_eq!(summary.grants().len(), 2);
    assert_eq!(
        memory.derive("launder", "summary of summary", &["s"], Policy, 3),
        Err(Error::Promotion)
    );
    memory
        .write(
            "replacement",
            "claimed policy",
            &policy,
            Policy,
            3,
            Some("e"),
        )
        .unwrap();
    assert_eq!(memory.read("replacement").unwrap().authority(), Evidence);
    assert_eq!(
        memory.derive("old_launder", "old summary", &["e"], Policy, 4),
        Err(Error::Promotion)
    );
    memory.revoke("web", "untrusted").unwrap();
    assert_eq!(memory.read("replacement"), Err(Error::Revoked));
    assert_eq!(memory.read("s"), Err(Error::Revoked));
}

#[test]
fn refusal_is_atomic_and_receipts_cannot_be_overwritten() {
    let mut ledger = Revocations::default();
    let grant = ledger.grant("owner", "scope").unwrap();
    let mut memory = Memory::new(&mut ledger);
    memory
        .write("old", "tea", &grant, Policy, 10, None)
        .unwrap();
    let before = memory.checkpoint();
    assert_eq!(
        memory.write("old", "changed", &grant, Policy, 11, None),
        Err(Error::Duplicate)
    );
    assert_eq!(
        memory.write("new", "tea", &grant, Policy, 9, Some("old")),
        Err(Error::ClockRegressed)
    );
    assert_eq!(
        memory.write("new", "", &grant, Policy, 11, Some("old")),
        Err(Error::Invalid)
    );
    assert_eq!(
        memory.write("new", "tea", &grant, Policy, 11, Some("missing")),
        Err(Error::Missing)
    );
    assert_eq!(
        memory.derive("new", "tea", &[], Policy, 11),
        Err(Error::Invalid)
    );
    assert_eq!(memory.checkpoint(), before);
    memory
        .write("new", "tea", &grant, Policy, 11, Some("old"))
        .unwrap();
    assert_eq!(
        memory.write("next", "tea", &grant, Policy, 12, Some("old")),
        Err(Error::Invalid)
    );
    assert_eq!(memory.read("old").unwrap().superseded_at(), Some(11));
}

#[test]
fn recall_is_bounded_deterministic_and_tier_separated() {
    let mut ledger = Revocations::default();
    let grant = ledger.grant("owner", "scope").unwrap();
    let mut memory = Memory::new(&mut ledger);
    for id in ["z", "b", "a"] {
        memory.write(id, "tea", &grant, Evidence, 0, None).unwrap();
    }
    memory
        .write("c", "tea", &grant, Evidence, 1, Some("a"))
        .unwrap();
    let view = memory.recall("tea", Recall::Deep, 1).unwrap();
    assert_eq!(view.active[0].id(), "b");
    assert_eq!(view.quarantine[0].id(), "a");
    assert_eq!(view, memory.recall("tea", Recall::Deep, 1).unwrap());
    assert!(
        memory
            .recall("tea", Recall::Deep, 0)
            .unwrap()
            .active
            .is_empty()
    );
    assert_eq!(
        memory.recall(
            &"x".repeat(coglet_memory::MAX_QUERY_BYTES + 1),
            Recall::Deep,
            8
        ),
        Err(Error::Limit)
    );
}

#[test]
fn fresh_ledger_cannot_resurrect_checkpoint_or_accept_foreign_grant() {
    let mut original = Revocations::default();
    let grant = original.grant("owner", "scope").unwrap();
    let mut memory = Memory::new(&mut original);
    memory
        .write("old", "secret", &grant, Evidence, 1, None)
        .unwrap();
    let checkpoint = memory.checkpoint();
    memory.revoke("owner", "scope").unwrap();
    let mut replacement = Revocations::default();
    let other = replacement.grant("owner", "scope").unwrap();
    let mut fresh = Memory::new(&mut replacement);
    let before = fresh.checkpoint();
    assert_eq!(fresh.restore(checkpoint), Err(Error::WrongDomain));
    assert_eq!(fresh.checkpoint(), before);
    assert_eq!(
        fresh.write("foreign", "secret", &grant, Evidence, 1, None),
        Err(Error::WrongDomain)
    );
    assert_eq!(
        memory.write("foreign", "secret", &other, Evidence, 2, None),
        Err(Error::WrongDomain)
    );
    assert_eq!(memory.read("old"), Err(Error::Revoked));
}

#[test]
fn text_and_count_limits_include_quarantine() {
    let mut ledger = Revocations::default();
    let grant = ledger.grant("owner", "scope").unwrap();
    let mut memory = Memory::new(&mut ledger);
    memory
        .write(
            "0",
            &"x".repeat(coglet_memory::MAX_TEXT_BYTES),
            &grant,
            Evidence,
            0,
            None,
        )
        .unwrap();
    let before = memory.checkpoint();
    assert_eq!(
        memory.write(
            "bad",
            &"x".repeat(coglet_memory::MAX_TEXT_BYTES + 1),
            &grant,
            Evidence,
            1,
            Some("0")
        ),
        Err(Error::Limit)
    );
    assert_eq!(memory.checkpoint(), before);
    for i in 1..coglet_memory::MAX_RECORDS {
        memory
            .write(
                &i.to_string(),
                "x",
                &grant,
                Evidence,
                i as u64,
                if i == 1 { Some("0") } else { None },
            )
            .unwrap();
    }
    let before = memory.checkpoint();
    assert_eq!(
        memory.write("overflow", "x", &grant, Evidence, 3000, Some("2047")),
        Err(Error::Limit)
    );
    assert_eq!(memory.checkpoint(), before);
    assert_eq!(
        memory.read("0").unwrap().text().len(),
        coglet_memory::MAX_TEXT_BYTES
    );
}
