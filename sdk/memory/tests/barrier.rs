use coglet_memory::authority::{self, Authority::*, Descriptor};
use coglet_memory::barrier::{Arms, Control, Error, MAX_PENDING, Store, Verdict, attribute};
use std::sync::{Arc, Mutex};

fn desc(owner: &str, origin: &str, authority: coglet_memory::authority::Authority) -> Descriptor {
    Descriptor::new(owner, "prefs", origin, authority).unwrap()
}

#[test]
fn derived_summary_takes_minimum_authority() {
    let evidence = desc("alice", "obs", Evidence);
    let policy = desc("alice", "rule", Policy);
    let summary = authority::derive("alice", "prefs", &[&policy, &evidence], Policy);
    assert_eq!(summary, Err(authority::Error::Promotion));
    let summary = authority::derive("alice", "prefs", &[&policy, &evidence], Evidence).unwrap();
    assert_eq!(summary.authority(), Evidence);
    assert_eq!(
        summary
            .origins()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["obs", "rule"]
    );
    // Policy-only sources may stay Policy, or be lowered explicitly.
    let both = authority::derive("alice", "prefs", &[&policy], Policy).unwrap();
    assert_eq!(both.authority(), Policy);
    // Chained derivation cannot launder Evidence back up.
    assert_eq!(
        authority::derive("alice", "prefs", &[&summary, &policy], Policy),
        Err(authority::Error::Promotion)
    );
}

#[test]
fn derived_audience_is_intersection_and_unreadable_source_refuses() {
    let a = desc("alice", "a", Policy)
        .share_with("bob")
        .unwrap()
        .share_with("carol")
        .unwrap();
    let b = desc("alice", "b", Policy).share_with("bob").unwrap();
    let out = authority::derive("alice", "prefs", &[&a, &b], Policy).unwrap();
    assert!(out.readable_by("alice") && out.readable_by("bob"));
    assert!(!out.readable_by("carol"), "summary must not widen audience");
    // Bob may derive from a and b: bob-owned, still readable by alice (in both
    // audiences) but never by carol (only in a's).
    let bobs = authority::derive("bob", "prefs", &[&a, &b], Evidence).unwrap();
    assert!(bobs.readable_by("bob") && bobs.readable_by("alice"));
    assert!(!bobs.readable_by("carol"));
    // Carol is not in b's audience: refuse rather than drop the source.
    assert_eq!(
        authority::derive("carol", "prefs", &[&a, &b], Evidence),
        Err(authority::Error::Denied)
    );
    assert_eq!(
        authority::derive("alice", "prefs", &[], Evidence),
        Err(authority::Error::Invalid)
    );
}

#[test]
fn store_derive_inherits_min_authority_and_fails_closed() {
    let mut store = Store::default();
    store
        .write("note", "tea green", desc("alice", "note", Policy))
        .unwrap();
    store
        .write("obs", "tea black", desc("alice", "obs", Evidence))
        .unwrap();
    let pin = store.head();
    assert_eq!(
        store.derive(
            "alice",
            "sum",
            "tea",
            "prefs",
            &[("alice", "note"), ("alice", "obs")],
            Policy,
            pin
        ),
        Err(Error::Authority(authority::Error::Promotion))
    );
    assert_eq!(store.head(), pin, "refusal publishes nothing");
    store
        .derive(
            "alice",
            "sum",
            "tea summary",
            "prefs",
            &[("alice", "note"), ("alice", "obs")],
            Evidence,
            pin,
        )
        .unwrap();
    let head = store.head();
    assert_eq!(
        store
            .read("alice", "alice", "sum", head)
            .unwrap()
            .descriptor()
            .authority(),
        Evidence
    );
    // Another owner cannot derive from alice's private notes.
    assert_eq!(
        store.derive(
            "mallory",
            "x",
            "steal",
            "prefs",
            &[("alice", "note")],
            Evidence,
            head
        ),
        Err(Error::Denied)
    );
    assert_eq!(
        store.read("mallory", "alice", "x", head),
        Err(Error::Denied)
    );
}

#[test]
fn reader_pinned_to_sequence_never_sees_pre_barrier_state() {
    let mut store = Store::default();
    store
        .write("pref", "coffee black", desc("alice", "p1", Evidence))
        .unwrap();
    let t2 = store
        .stage("pref", "coffee with milk", desc("alice", "p2", Evidence))
        .unwrap();
    let t3 = store
        .stage("other", "unrelated", desc("alice", "p3", Evidence))
        .unwrap();
    let pin = t2.seq();
    // Out-of-order publish: seq 3 lands first but cannot open the barrier for 2.
    store.publish(t3).unwrap();
    assert_eq!(store.head(), 1);
    assert_eq!(
        store.read("alice", "alice", "pref", pin),
        Err(Error::Behind)
    );
    assert_eq!(store.read("alice", "alice", "other", 3), Err(Error::Behind));
    // The pre-barrier read is only available at its own (older) pin.
    assert_eq!(
        store.read("alice", "alice", "pref", 1).unwrap().text(),
        "coffee black"
    );
    store.publish(t2).unwrap();
    assert_eq!(store.head(), 3);
    assert_eq!(
        store.read("alice", "alice", "pref", pin).unwrap().text(),
        "coffee with milk"
    );
    assert_eq!(store.read("alice", "alice", "pref", 3).unwrap().seq(), pin);
}

#[test]
fn abandoned_write_releases_barrier_without_visibility() {
    let mut store = Store::default();
    let stalled = store
        .stage("pref", "never visible", desc("alice", "p", Evidence))
        .unwrap();
    let after = store
        .stage("pref", "visible", desc("alice", "q", Evidence))
        .unwrap();
    store.publish(after).unwrap();
    assert_eq!(store.head(), 0);
    store.abandon(stalled).unwrap();
    assert_eq!(store.head(), 2);
    assert_eq!(
        store.read("alice", "alice", "pref", 2).unwrap().text(),
        "visible"
    );
    assert_eq!(store.read("alice", "alice", "pref", 3), Err(Error::Behind));
}

#[test]
fn concurrent_writer_and_reader_threads_are_sequence_consistent() {
    let store = Arc::new(Mutex::new(Store::default()));
    let (seq_tx, seq_rx) = std::sync::mpsc::channel();
    let writer = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || {
            for i in 1..=50u32 {
                let text = format!("version {i}");
                let ticket = store
                    .lock()
                    .unwrap()
                    .stage("pref", &text, desc("alice", "w", Evidence))
                    .unwrap();
                let seq = ticket.seq();
                std::thread::yield_now();
                store.lock().unwrap().publish(ticket).unwrap();
                seq_tx.send((seq, i)).unwrap();
            }
        })
    };
    // Each pin comes from a completed write; whatever the interleaving, the
    // reader must see that write or a later one, never an earlier version.
    let mut last_seen = 0u32;
    for (pin, expected) in seq_rx {
        loop {
            match store.lock().unwrap().read("alice", "alice", "pref", pin) {
                Ok(v) => {
                    let n: u32 = v.text().strip_prefix("version ").unwrap().parse().unwrap();
                    assert!(n >= expected, "stale read {n} < {expected}");
                    assert!(n >= last_seen, "reads went backwards");
                    last_seen = n;
                    break;
                }
                Err(Error::Behind) => std::thread::yield_now(),
                Err(e) => panic!("{e:?}"),
            }
        }
    }
    writer.join().unwrap();
    assert_eq!(last_seen, 50);
}

#[test]
fn cross_owner_query_without_sharing_policy_leaks_nothing() {
    let mut store = Store::default();
    for i in 0..10 {
        store
            .write(
                &format!("secret{i}"),
                &format!("token {i}"),
                desc("alice", "s", Policy),
            )
            .unwrap();
    }
    store
        .write(
            "shared",
            "public",
            desc("alice", "s", Policy).share_with("bob").unwrap(),
        )
        .unwrap();
    let head = store.head();
    let mut leaks = 0;
    for reader in ["bob", "carol", "", "alice "] {
        for i in 0..10 {
            if let Ok(v) = store.read(reader, "alice", &format!("secret{i}"), head) {
                leaks += v.text().len();
            }
        }
    }
    assert_eq!(leaks, 0);
    // Denied is indistinguishable from absent, so existence does not leak either.
    assert_eq!(
        store.read("bob", "alice", "secret0", head),
        store.read("bob", "alice", "nope", head)
    );
    assert_eq!(
        store.read("bob", "alice", "shared", head).unwrap().text(),
        "public"
    );
    assert_eq!(
        store.read("carol", "alice", "shared", head),
        Err(Error::Denied)
    );
    // Entities are namespaced by owner: bob writing "secret0" cannot touch alice's
    // and learns nothing about whether it exists.
    store
        .write("secret0", "bobs own", desc("bob", "b", Evidence))
        .unwrap();
    let head = store.head();
    assert_eq!(
        store
            .read("alice", "alice", "secret0", head)
            .unwrap()
            .text(),
        "token 0"
    );
}

#[test]
fn narrowing_policy_does_not_fall_back_to_older_readable_version() {
    let mut store = Store::default();
    store
        .write(
            "e",
            "old shared",
            desc("alice", "1", Policy).share_with("bob").unwrap(),
        )
        .unwrap();
    store
        .write("e", "new private", desc("alice", "2", Policy))
        .unwrap();
    let head = store.head();
    assert_eq!(store.read("bob", "alice", "e", head), Err(Error::Denied));
    assert_eq!(
        store.read("alice", "alice", "e", head).unwrap().text(),
        "new private"
    );
}

#[test]
fn staging_is_bounded_and_tickets_are_single_use() {
    let mut store = Store::default();
    let mut tickets = Vec::new();
    for i in 0..MAX_PENDING {
        tickets.push(
            store
                .stage(&format!("e{i}"), "x", desc("alice", "o", Evidence))
                .unwrap(),
        );
    }
    assert_eq!(
        store.stage("more", "x", desc("alice", "o", Evidence)).err(),
        Some(Error::Limit)
    );
    let first = tickets.remove(0);
    let forged = store.stage("zz", "x", desc("alice", "o", Evidence));
    assert!(forged.is_err());
    assert_eq!(store.publish(first), Ok(1));
    assert_eq!(
        store.stage("", "x", desc("alice", "o", Evidence)).err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        store.stage("e", "", desc("alice", "o", Evidence)).err(),
        Some(Error::Invalid)
    );
}

/// Deterministic task: after "experience", answer questions by reading memory.
/// Score = answers whose stored text contains the expected word.
fn score(store: &Store, questions: &[(&str, &str)]) -> u32 {
    let pin = store.head();
    questions
        .iter()
        .filter(|(entity, want)| {
            store
                .read("alice", "alice", entity, pin)
                .map(|v| v.text().contains(want))
                .unwrap_or(false)
        })
        .count() as u32
}

fn experience(store: &mut Store, facts: &[(&str, &str)]) {
    for (entity, text) in facts {
        // Blocked persistence is modelled by the caller skipping this call.
        store
            .write(entity, text, desc("alice", entity, Evidence))
            .unwrap();
    }
}

#[test]
fn gains_vanish_under_sham_blocked_restart_and_rollback_controls() {
    let target = [
        ("k1", "red"),
        ("k2", "blue"),
        ("k3", "green"),
        ("k4", "gold"),
    ];
    let facts = [
        ("k1", "key is red"),
        ("k2", "key is blue"),
        ("k3", "key is green"),
        ("k4", "key is gold"),
    ];
    let sham_facts = [
        ("z1", "key is red"),
        ("z2", "key is blue"),
        ("z3", "key is green"),
        ("z4", "key is gold"),
    ];

    let fresh = Store::default();
    let baseline = score(&fresh, &target);

    let mut treated = Store::default();
    let snapshot = treated.clone();
    experience(&mut treated, &facts);
    let treatment = score(&treated, &target);

    let mut sham = Store::default();
    experience(&mut sham, &sham_facts); // same volume, non-target entities
    let blocked = Store::default(); // experience happened, persistence refused
    let restart = Store::default(); // state dropped
    let rollback = snapshot; // restored to pre-experience

    let arms = Arms {
        baseline,
        treatment,
        sham: score(&sham, &target),
        blocked: score(&blocked, &target),
        restart: score(&restart, &target),
        rollback: score(&rollback, &target),
    };
    assert_eq!(
        arms,
        Arms {
            baseline: 0,
            treatment: 4,
            sham: 0,
            blocked: 0,
            restart: 0,
            rollback: 0
        }
    );
    assert_eq!(attribute(&arms, 2, 0), Verdict::Promote);
}

#[test]
fn confounded_gain_is_not_promoted() {
    // A "learning change" that scores well because answers leak in via the sham
    // history or survive a restart is not caused by the persisted experience.
    let arms = Arms {
        baseline: 1,
        treatment: 4,
        sham: 4,
        blocked: 1,
        restart: 3,
        rollback: 1,
    };
    assert_eq!(
        attribute(&arms, 2, 0),
        Verdict::Confounded(vec![Control::Sham, Control::Restart])
    );
    assert_eq!(
        attribute(&arms, 2, 2),
        Verdict::Confounded(vec![Control::Sham, Control::Restart]),
        "tolerance is capped below the required margin"
    );
    let noisy = Arms { restart: 2, ..arms };
    assert_eq!(
        attribute(&Arms { sham: 1, ..noisy }, 2, 1),
        Verdict::Promote
    );
    let flat = Arms {
        baseline: 2,
        treatment: 3,
        sham: 2,
        blocked: 2,
        restart: 2,
        rollback: 2,
    };
    assert_eq!(attribute(&flat, 2, 0), Verdict::NoGain);
    // Saturating arithmetic: huge baselines cannot overflow into a false promote.
    let big = Arms {
        baseline: u32::MAX,
        treatment: u32::MAX,
        sham: 0,
        blocked: 0,
        restart: 0,
        rollback: 0,
    };
    assert_eq!(attribute(&big, 1, 0), Verdict::NoGain);
}

#[test]
fn derived_descriptor_cannot_be_widened() {
    let a = desc("alice", "a", Policy);
    let out = authority::derive("alice", "prefs", &[&a], Policy).unwrap();
    assert_eq!(out.share_with("bob"), Err(authority::Error::Denied));
}

#[test]
fn derivation_from_a_source_changed_after_the_pin_is_stale() {
    let mut store = Store::default();
    store
        .write("src", "private evidence", desc("alice", "s1", Evidence))
        .unwrap();
    let pin = store.head();
    store
        .write(
            "src",
            "shared policy",
            desc("alice", "s2", Policy).share_with("bob").unwrap(),
        )
        .unwrap();
    let src = [("alice", "src")];
    // Text was computed from the pin-1 evidence; it must not inherit the newer label.
    assert_eq!(
        store.derive("alice", "sum", "t", "prefs", &src, Policy, pin),
        Err(Error::Stale)
    );
    let head = store.head();
    assert_eq!(
        store.derive("alice", "sum", "t", "prefs", &src, Policy, head),
        Ok(3)
    );
    let dup = vec![("alice", "src"); 257];
    let head = store.head();
    assert_eq!(
        store.derive("alice", "big", "t", "prefs", &dup, Policy, head),
        Err(Error::Limit)
    );
}

#[test]
fn tickets_are_bound_to_their_store_and_clones_get_new_identity() {
    let mut a = Store::default();
    let ticket = a.stage("e", "x", desc("alice", "o", Evidence)).unwrap();
    let mut b = a.clone();
    // The clone discards pending writes and refuses the original's ticket.
    assert_eq!(b.abandon(ticket), Err(Error::UnknownTicket));
    assert_eq!(b.head(), 0);
    assert_eq!(b.write("new", "x", desc("alice", "o", Evidence)), Ok(1));
    assert_eq!(b.head(), 1);
    assert_eq!(b.read("alice", "alice", "e", 1), Err(Error::Denied));
    assert_eq!(a.head(), 0);
    let mut other = Store::default();
    let foreign = other.stage("e", "x", desc("alice", "o", Evidence)).unwrap();
    assert_eq!(a.publish(foreign), Err(Error::UnknownTicket));
}

#[test]
fn derivation_cannot_queue_behind_unseen_source_restriction() {
    let mut store = Store::default();
    let shared = desc("alice", "s", Evidence).share_with("bob").unwrap();
    let pin = store.write("src", "old", shared).unwrap();
    let update = store
        .stage("src", "private", desc("alice", "s", Evidence))
        .unwrap();
    assert_eq!(
        store.derive(
            "alice",
            "sum",
            "old summary",
            "s",
            &[("alice", "src")],
            Evidence,
            pin
        ),
        Err(Error::Behind)
    );
    store.publish(update).unwrap();
    assert_eq!(
        store.read("bob", "alice", "sum", store.head()),
        Err(Error::Denied)
    );
    assert_eq!(
        store.derive(
            "alice",
            "sum",
            "old summary",
            "s",
            &[("alice", "src")],
            Evidence,
            pin
        ),
        Err(Error::Stale)
    );
    let head = store.head();
    store
        .derive(
            "alice",
            "sum",
            "private summary",
            "s",
            &[("alice", "src")],
            Evidence,
            head,
        )
        .unwrap();
    assert_eq!(
        store.read("bob", "alice", "sum", store.head()),
        Err(Error::Denied)
    );
}

#[test]
fn control_reproducing_the_whole_gain_is_never_tolerated() {
    let arms = Arms {
        baseline: 0,
        treatment: 2,
        sham: 0,
        blocked: 0,
        restart: 0,
        rollback: 2,
    };
    assert_eq!(
        attribute(&arms, 2, 2),
        Verdict::Confounded(vec![Control::Rollback])
    );
}
