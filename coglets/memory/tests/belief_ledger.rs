//! Belief ledger (DISCERN): exercised through the public guest wake API and the
//! serialized `/data` state, plus direct ledger bounds.
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory::index::{INDEX_VERSION, Index};
use coglet_memory_guest::beliefs::*;
use coglet_memory_guest::{CANDIDATES, SEED, STATE, wake};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const SOURCE: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[derive(Default, Clone)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no host effects/logs")
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|bytes| {
            bytes
                .get(offset as usize..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert!([STATE, CANDIDATES].contains(&p));
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
fn host() -> Overlay {
    let mut h = Overlay::default();
    h.files.insert(
        SEED.into(),
        Index::build(INDEX_VERSION, vec![])
            .unwrap()
            .encode()
            .unwrap(),
    );
    h
}
fn inbox(h: &mut Overlay, n: u64, command: Value) -> Event {
    let id = format!("{n:032x}");
    let e = json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"memory.command","payload":command,"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":SOURCE,"event":e});
    let bytes = h.files.entry("/data/inbox.jsonl".into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap()
}
/// Transactional overlay: a failed guest step publishes nothing.
fn run(h: &mut Overlay, events: &[Event]) -> Result<(), HostError> {
    let mut staged = h.clone();
    let result = wake(&mut Context::new(&mut staged, 0, 0, 0), events);
    if result.is_ok() {
        *h = staged;
    }
    result
}
fn claim(id: &str, ns: &str, entity: &str, eid: &str, attr: &str, value: &str, ts: u64) -> Claim {
    Claim {
        id: id.into(),
        namespace: ns.into(),
        entity: entity.into(),
        entity_id: eid.into(),
        attribute: attr.into(),
        value: value.into(),
        source: format!("src-{id}"),
        timestamp: ts,
        supersedes: vec![],
        conflicts_with: vec![],
        cash_out: None,
    }
}
fn q(ns: &str, entity: &str, eid: Option<&str>, attr: &str) -> Query {
    Query {
        namespace: ns.into(),
        entity: entity.into(),
        entity_id: eid.map(Into::into),
        attribute: attr.into(),
    }
}
/// One guest wake per command; returns the single belief reply.
fn send(h: &mut Overlay, n: &mut u64, command: Value) -> Result<BeliefReply, HostError> {
    let e = inbox(h, *n, json!({"version":1,"command":command}));
    run(h, &[e])?;
    *n += 1;
    let out: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    let entry = out["beliefs"][0]["reply"].clone();
    Ok(serde_json::from_value(entry).unwrap())
}
fn append(h: &mut Overlay, n: &mut u64, c: &Claim) -> BeliefReply {
    send(h, n, json!({"op":"belief_append","claim":c})).unwrap()
}
fn resolve(h: &mut Overlay, n: &mut u64, query: &Query) -> Resolution {
    match send(h, n, json!({"op":"belief_resolve","query":query})).unwrap() {
        BeliefReply::Resolved { resolution } => resolution,
        other => panic!("unexpected {other:?}"),
    }
}
fn state_claims(h: &Overlay) -> Vec<Claim> {
    let state: Value = serde_json::from_slice(&h.files[STATE]).unwrap();
    serde_json::from_value(state["beliefs"].clone()).unwrap_or_default()
}
fn rejected(r: BeliefReply) -> Reject {
    match r {
        BeliefReply::Rejected { reject } => reject,
        other => panic!("expected rejection, got {other:?}"),
    }
}
fn appended(r: BeliefReply) {
    assert!(matches!(r, BeliefReply::Appended { .. }), "{r:?}");
}

#[test]
fn conflicting_writes_both_preserved_with_provenance_then_abstain() {
    let (mut h, mut n) = (host(), 0);
    let a = claim("a", "home", "thermostat", "t1", "mode", "heat", 10);
    let mut b = claim("b", "home", "thermostat", "t1", "mode", "cool", 20);
    b.conflicts_with = vec!["a".into()];
    appended(append(&mut h, &mut n, &a));
    appended(append(&mut h, &mut n, &b));
    // Nothing overwritten: both claims with source, timestamp and entity survive.
    assert_eq!(state_claims(&h), vec![a.clone(), b.clone()]);
    assert_eq!(state_claims(&h)[1].source, "src-b");
    match resolve(&mut h, &mut n, &q("home", "thermostat", Some("t1"), "mode")) {
        Resolution::Abstain {
            reason: AbstainReason::UnresolvedConflict { claim_ids, total },
        } => {
            assert_eq!((claim_ids, total), (vec!["a".to_string(), "b".into()], 2));
        }
        other => panic!("{other:?}"),
    }
    // Resolution is read-only: it does not change the ledger.
    assert_eq!(state_claims(&h), vec![a, b]);
}

#[test]
fn valid_supersession_resolves_to_current_and_keeps_history() {
    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("a", "home", "lamp", "l1", "state", "on", 1),
    ));
    let mut b = claim("b", "home", "lamp", "l1", "state", "off", 2);
    b.supersedes = vec!["a".into()];
    appended(append(&mut h, &mut n, &b));
    match resolve(&mut h, &mut n, &q("home", "lamp", None, "state")) {
        Resolution::Current { claim } => {
            assert_eq!((claim.id.as_str(), claim.value.as_str()), ("b", "off"));
            assert_eq!((claim.source.as_str(), claim.timestamp), ("src-b", 2));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        state_claims(&h).len(),
        2,
        "superseded claim stays as history"
    );
    // A superseded claim cannot be superseded twice.
    let mut c = claim("c", "home", "lamp", "l1", "state", "on", 3);
    c.supersedes = vec!["a".into()];
    assert_eq!(
        rejected(append(&mut h, &mut n, &c)),
        Reject::AlreadySuperseded { id: "a".into() }
    );
    // Same value from a second source is corroboration, not conflict; newest wins.
    appended(append(
        &mut h,
        &mut n,
        &claim("d", "home", "lamp", "l1", "state", "off", 5),
    ));
    match resolve(&mut h, &mut n, &q("home", "lamp", None, "state")) {
        Resolution::Current { claim } => assert_eq!(claim.id, "d"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn explicit_conflict_edge_abstains_even_with_equal_values_and_supersession_clears_it() {
    let mut l = Ledger::new();
    l.append(claim("a", "ns", "e", "", "k", "same", 1)).unwrap();
    let mut b = claim("b", "ns", "e", "", "k", "same", 2);
    b.conflicts_with = vec!["a".into()];
    l.append(b).unwrap();
    assert!(matches!(
        l.resolve(&q("ns", "e", None, "k")),
        Resolution::Abstain {
            reason: AbstainReason::UnresolvedConflict { .. }
        }
    ));
    let mut c = claim("c", "ns", "e", "", "k", "same", 3);
    c.supersedes = vec!["a".into(), "b".into()];
    l.append(c).unwrap();
    assert!(matches!(
        l.resolve(&q("ns", "e", None, "k")),
        Resolution::Current { .. }
    ));
}

#[test]
fn guest_explicit_conflict_abstains_until_cash_out_and_retains_history() {
    // Equal values isolate the explicit edge from implicit value disagreement.
    // Resolve either endpoint by supersession to exercise both edge directions.
    for superseded in ["a", "b"] {
        let (mut h, mut n) = (host(), 0);
        let a = claim("a", "home", "lamp", "l1", "state", "on", 10);
        let mut b = claim("b", "home", "lamp", "l1", "state", "on", 20);
        b.conflicts_with = vec!["a".into()];
        appended(append(&mut h, &mut n, &a));
        appended(append(&mut h, &mut n, &b));
        let query = q("home", "lamp", Some("l1"), "state");
        let unresolved = Resolution::Abstain {
            reason: AbstainReason::UnresolvedConflict {
                claim_ids: vec!["a".into(), "b".into()],
                total: 2,
            },
        };
        assert_eq!(resolve(&mut h, &mut n, &query), unresolved);
        assert_eq!(state_claims(&h), vec![a.clone(), b.clone()]);
        // Each command reloads serialized state; a fresh overlay must abstain too.
        let mut restarted = h.clone();
        assert_eq!(resolve(&mut restarted, &mut n, &query), unresolved);

        let mut cash_out = claim("c", "home", "lamp", "l1", "state", "on", 30);
        cash_out.supersedes = vec![superseded.into()];
        cash_out.cash_out = Some(CashOut {
            entity: None,
            entity_id: None,
            attribute: None,
            check: Check::Equals { value: "on".into() },
        });
        appended(append(&mut restarted, &mut n, &cash_out));
        assert_eq!(
            resolve(&mut restarted, &mut n, &query),
            Resolution::Current {
                claim: View {
                    id: "c".into(),
                    entity_id: "l1".into(),
                    value: "on".into(),
                    source: "src-c".into(),
                    timestamp: 30,
                }
            }
        );
        assert_eq!(state_claims(&restarted), vec![a, b, cash_out]);
    }
}

#[test]
fn guest_cross_key_conflicts_abstain_from_either_endpoint_only() {
    let (mut h, mut n) = (host(), 0);
    let a = claim("a", "home", "lamp", "l1", "state", "on", 10);
    let mut b = claim("b", "home", "switch", "s1", "position", "off", 20);
    b.conflicts_with = vec!["a".into()];
    let unrelated = claim("u", "home", "lamp", "l2", "state", "on", 30);
    for c in [&a, &b, &unrelated] {
        appended(append(&mut h, &mut n, c));
    }
    let queries = [
        q("home", "lamp", Some("l1"), "state"),
        q("home", "switch", Some("s1"), "position"),
    ];
    for query in &queries {
        assert_eq!(
            resolve(&mut h, &mut n, query),
            Resolution::Abstain {
                reason: AbstainReason::UnresolvedConflict {
                    claim_ids: vec!["a".into(), "b".into()],
                    total: 2,
                }
            }
        );
    }
    assert!(matches!(
        resolve(&mut h, &mut n, &q("home", "lamp", Some("l2"), "state")),
        Resolution::Current { claim } if claim.id == "u"
    ));
    // A separate refutation claim retires only the conflicting switch claim.
    // The original lamp claim, not a synthesized merge, now survives unchanged.
    let mut refutation = claim("r", "home", "review", "r1", "result", "refuted b", 40);
    refutation.supersedes = vec!["b".into()];
    refutation.cash_out = Some(CashOut {
        entity: Some("lamp".into()),
        entity_id: Some("l1".into()),
        attribute: Some("state".into()),
        check: Check::Equals { value: "on".into() },
    });
    appended(append(&mut h, &mut n, &refutation));
    assert_eq!(
        resolve(&mut h, &mut n, &queries[0]),
        Resolution::Current {
            claim: View {
                id: a.id.clone(),
                entity_id: a.entity_id.clone(),
                value: a.value.clone(),
                source: a.source.clone(),
                timestamp: a.timestamp,
            }
        }
    );
    assert_eq!(
        resolve(&mut h, &mut n, &queries[1]),
        Resolution::Abstain {
            reason: AbstainReason::NoEvidence
        }
    );
    assert_eq!(state_claims(&h), vec![a, b, unrelated, refutation]);
}

#[test]
fn ambiguous_entity_collision_abstains_until_disambiguated() {
    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("a", "crm", "alice", "p1", "city", "Paris", 1),
    ));
    appended(append(
        &mut h,
        &mut n,
        &claim("b", "crm", "alice", "p2", "city", "Rome", 2),
    ));
    match resolve(&mut h, &mut n, &q("crm", "alice", None, "city")) {
        Resolution::Abstain {
            reason: AbstainReason::AmbiguousEntity { entity_ids, total },
        } => assert_eq!(
            (entity_ids, total),
            (vec!["p1".to_string(), "p2".into()], 2)
        ),
        other => panic!("{other:?}"),
    }
    match resolve(&mut h, &mut n, &q("crm", "alice", Some("p2"), "city")) {
        Resolution::Current { claim } => assert_eq!(claim.value, "Rome"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        resolve(&mut h, &mut n, &q("crm", "bob", None, "city")),
        Resolution::Abstain {
            reason: AbstainReason::NoEvidence
        }
    );
}

fn setpoint(id: &str, value: &str, ts: u64) -> Claim {
    let mut c = claim(id, "home", "thermostat", "t1", "setpoint", value, ts);
    c.cash_out = Some(CashOut {
        entity: None,
        entity_id: None,
        attribute: None,
        check: Check::IntRange { min: 15, max: 25 },
    });
    c
}
/// door is "open" only while the alarm is verified disarmed.
fn door_open(id: &str, ts: u64) -> Claim {
    let mut c = claim(id, "home", "door", "d1", "state", "open", ts);
    c.cash_out = Some(CashOut {
        entity: Some("alarm".into()),
        entity_id: Some("a1".into()),
        attribute: Some("armed".into()),
        check: Check::Equals {
            value: "false".into(),
        },
    });
    c
}

#[test]
fn failed_cash_out_update_is_rejected_atomically_unless_superseded() {
    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("alarm0", "home", "alarm", "a1", "armed", "false", 1),
    ));
    appended(append(&mut h, &mut n, &door_open("door0", 2)));
    appended(append(&mut h, &mut n, &setpoint("sp0", "20", 3)));
    let committed = h.files.clone();
    let claims = state_claims(&h);

    // Arming the alarm would break the verified door claim: refused.
    let mut arm = claim("alarm1", "home", "alarm", "a1", "armed", "true", 4);
    arm.supersedes = vec!["alarm0".into()];
    assert_eq!(
        rejected(append(&mut h, &mut n, &arm)),
        Reject::InvariantViolated {
            claim_id: "door0".into()
        }
    );
    // A conflicting write against a verified setpoint is refused too.
    assert_eq!(
        rejected(append(
            &mut h,
            &mut n,
            &claim("sp1", "home", "thermostat", "t1", "setpoint", "40", 5)
        )),
        Reject::InvariantViolated {
            claim_id: "sp0".into()
        }
    );
    // A claim whose own cash-out fails at write time is refused.
    assert_eq!(
        rejected(append(&mut h, &mut n, &setpoint("sp2", "99", 6))),
        Reject::InvariantViolated {
            claim_id: "sp0".into()
        }
    );
    assert_eq!(
        state_claims(&h),
        claims,
        "failed updates leave the ledger unchanged"
    );
    let mut fresh = Ledger::new();
    assert_eq!(
        rejected_direct(&mut fresh, setpoint("sp9", "99", 1)),
        Reject::CashOutFailed
    );
    assert_eq!(fresh.len(), 0);
    // Only the cursor and reply moved; claims bytes identical to before.
    let before: Value = serde_json::from_slice(&committed[STATE]).unwrap();
    let after: Value = serde_json::from_slice(&h.files[STATE]).unwrap();
    assert_eq!(before["beliefs"], after["beliefs"]);

    // The same update with explicit supersession of the verified claim commits.
    let mut arm = claim("alarm1", "home", "alarm", "a1", "armed", "true", 7);
    arm.supersedes = vec!["alarm0".into(), "door0".into()];
    appended(append(&mut h, &mut n, &arm));
    // And a correction with a valid setpoint supersedes the old one.
    let mut sp = setpoint("sp3", "22", 8);
    sp.supersedes = vec!["sp0".into()];
    appended(append(&mut h, &mut n, &sp));
    match resolve(&mut h, &mut n, &q("home", "thermostat", None, "setpoint")) {
        Resolution::Current { claim } => assert_eq!(claim.value, "22"),
        other => panic!("{other:?}"),
    }
}
fn rejected_direct(l: &mut Ledger, c: Claim) -> Reject {
    let before = l.clone();
    let r = l.append(c).unwrap_err();
    assert_eq!(*l, before);
    r
}

#[test]
fn contradiction_density_is_deterministic_per_namespace() {
    let mut l = Ledger::new();
    for (id, e, v) in [
        ("a", "x", "1"),
        ("b", "y", "1"),
        ("c", "z", "1"),
        ("d", "z", "2"), // conflicts with c
        ("e", "w", "1"),
    ] {
        l.append(claim(id, "ns", e, "", "k", v, 1)).unwrap();
    }
    l.append(claim("o", "other", "z", "", "k", "9", 1)).unwrap();
    assert_eq!(
        l.density("ns"),
        Density {
            active_claims: 5,
            unresolved_conflicts: 1,
            per_100_milli: 20_000
        }
    );
    assert_eq!(l.density("other").per_100_milli, 0);
    assert_eq!(l.density("missing").active_claims, 0);
    // Resolving the conflict by supersession drops it from the diagnostic.
    let mut s = claim("s", "ns", "z", "", "k", "2", 2);
    s.supersedes = vec!["c".into(), "d".into()];
    l.append(s).unwrap();
    assert_eq!(l.density("ns").unresolved_conflicts, 0);
    assert_eq!(l.density("ns").active_claims, 4);
    // Same bytes, same answer.
    assert_eq!(
        Ledger::decode(&l.encode()).unwrap().density("ns"),
        l.density("ns")
    );

    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("c", "ns", "z", "", "k", "1", 1),
    ));
    appended(append(
        &mut h,
        &mut n,
        &claim("d", "ns", "z", "", "k", "2", 1),
    ));
    match send(
        &mut h,
        &mut n,
        json!({"op":"belief_density","namespace":"ns"}),
    )
    .unwrap()
    {
        BeliefReply::Density { density } => assert_eq!(density.per_100_milli, 50_000),
        other => panic!("{other:?}"),
    }
}

#[test]
fn restart_roundtrip_and_replay_are_deterministic() {
    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("a", "ns", "e", "i", "k", "1", 1),
    ));
    let mut b = claim("b", "ns", "e", "i", "k", "2", 2);
    b.supersedes = vec!["a".into()];
    appended(append(&mut h, &mut n, &b));
    appended(append(
        &mut h,
        &mut n,
        &claim("c", "ns", "e", "i", "k", "3", 3),
    ));
    // "Restart": a fresh host with only the persisted files resolves identically.
    let mut restarted = h.clone();
    let mut m = n;
    assert_eq!(
        resolve(&mut h, &mut n, &q("ns", "e", None, "k")),
        resolve(&mut restarted, &mut m, &q("ns", "e", None, "k"))
    );
    assert_eq!(h.files, restarted.files);
    // State serialization decodes back to the same ledger bytes.
    let claims = state_claims(&restarted);
    let ledger = Ledger::from_claims(claims.clone()).unwrap();
    assert_eq!(ledger.claims(), claims.as_slice());
    assert_eq!(Ledger::decode(&ledger.encode()).unwrap(), ledger);
    // Duplicate wake of a committed command is a no-op.
    let e = inbox(
        &mut restarted,
        n,
        json!({"version":1,"command":{"op":"belief_density","namespace":"ns"}}),
    );
    run(&mut restarted, std::slice::from_ref(&e)).unwrap();
    let once = restarted.files.clone();
    run(&mut restarted, &[e]).unwrap();
    assert_eq!(restarted.files, once);
}

#[test]
fn namespaces_are_isolated() {
    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("a", "red", "e", "", "k", "1", 1),
    ));
    appended(append(
        &mut h,
        &mut n,
        &claim("b", "blue", "e", "", "k", "2", 1),
    ));
    match resolve(&mut h, &mut n, &q("red", "e", None, "k")) {
        Resolution::Current { claim } => assert_eq!(claim.value, "1"),
        other => panic!("{other:?}"),
    }
    match resolve(&mut h, &mut n, &q("blue", "e", None, "k")) {
        Resolution::Current { claim } => assert_eq!(claim.value, "2"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        resolve(&mut h, &mut n, &q("green", "e", None, "k")),
        Resolution::Abstain {
            reason: AbstainReason::NoEvidence
        }
    );
    // Edges cannot cross namespaces.
    let mut x = claim("x", "blue", "e", "", "k", "3", 2);
    x.supersedes = vec!["a".into()];
    assert_eq!(
        rejected(append(&mut h, &mut n, &x)),
        Reject::CrossNamespaceEdge { id: "a".into() }
    );
    let mut y = claim("y", "blue", "e", "", "k", "3", 2);
    y.conflicts_with = vec!["a".into()];
    assert_eq!(
        rejected(append(&mut h, &mut n, &y)),
        Reject::CrossNamespaceEdge { id: "a".into() }
    );
}

#[test]
fn invalid_edges_and_fields_are_refused_without_change() {
    let mut l = Ledger::new();
    l.append(claim("a", "ns", "e", "", "k", "1", 5)).unwrap();
    let mut s = claim("s", "ns", "e", "", "k", "1", 6);
    s.supersedes = vec!["s".into()];
    assert_eq!(rejected_direct(&mut l, s), Reject::Cycle { id: "s".into() });
    let mut s = claim("s", "ns", "e", "", "k", "1", 6);
    s.conflicts_with = vec!["s".into()];
    assert_eq!(rejected_direct(&mut l, s), Reject::Cycle { id: "s".into() });
    let mut s = claim("s", "ns", "e", "", "k", "1", 4);
    s.supersedes = vec!["a".into()];
    assert_eq!(
        rejected_direct(&mut l, s),
        Reject::ForwardEdge { id: "a".into() }
    );
    let mut s = claim("s", "ns", "e", "", "k", "1", 6);
    s.supersedes = vec!["ghost".into()];
    assert_eq!(
        rejected_direct(&mut l, s),
        Reject::UnknownEdgeTarget { id: "ghost".into() }
    );
    assert_eq!(
        rejected_direct(&mut l, claim("a", "ns", "e", "", "k", "2", 9)),
        Reject::DuplicateId
    );
    let mut dup = claim("d", "ns", "e", "", "k", "1", 6);
    dup.supersedes = vec!["a".into(), "a".into()];
    assert_eq!(rejected_direct(&mut l, dup), bad_field("supersedes"));
    assert_eq!(
        rejected_direct(&mut l, claim("", "ns", "e", "", "k", "1", 6)),
        bad_field("id")
    );
    assert_eq!(
        rejected_direct(&mut l, claim("z", "ns", "e", "", "k", "bell\u{7}", 6)),
        bad_field("value")
    );
    let mut s = claim("s", "ns", "e", "", "k", "1", 6);
    s.cash_out = Some(CashOut {
        entity: None,
        entity_id: None,
        attribute: None,
        check: Check::OneOf { values: vec![] },
    });
    assert_eq!(rejected_direct(&mut l, s), bad_field("cash_out.check"));
    let mut mixed = claim("mixed", "ns", "e", "", "k", "1", 6);
    mixed.supersedes = (0..MAX_EDGES_PER_CLAIM).map(|i| format!("x{i}")).collect();
    mixed.conflicts_with = vec!["a".into()];
    assert_eq!(rejected_direct(&mut l, mixed), Reject::TooManyEdges);
    let mut noncanonical = l.encode();
    noncanonical.push(b' ');
    assert!(Ledger::decode(&noncanonical).is_err());
    // Crafted stored bytes with a forward edge or non-canonical order refuse to load.
    let mut early = claim("e1", "ns", "e", "", "k", "1", 1);
    early.supersedes = vec!["late".into()];
    let late = claim("late", "ns", "e", "", "k", "1", 9);
    assert!(Ledger::from_claims(vec![early.clone(), late.clone()]).is_err());
    assert!(Ledger::from_claims(vec![late, early]).is_err());
}
fn bad_field(f: &str) -> Reject {
    Reject::InvalidField { field: f.into() }
}

#[test]
fn tampered_state_refuses_and_unknown_fields_are_denied() {
    let (mut h, mut n) = (host(), 0);
    appended(append(
        &mut h,
        &mut n,
        &claim("a", "ns", "e", "", "k", "1", 1),
    ));
    let good = h.clone();
    // Non-canonical bytes (extra whitespace) refuse on the next wake.
    let mut t = good.clone();
    let mut bytes = t.files[STATE].clone();
    bytes.push(b' ');
    t.files.insert(STATE.into(), bytes);
    let e = inbox(
        &mut t,
        n,
        json!({"version":1,"command":{"op":"belief_density","namespace":"ns"}}),
    );
    assert!(run(&mut t, &[e]).is_err());
    // Unknown claim field and unknown command field are refused.
    for command in [
        json!({"op":"belief_append","claim":{"id":"z","namespace":"ns","entity":"e","attribute":"k","value":"1","source":"s","timestamp":1,"extra":1}}),
        json!({"op":"belief_resolve","query":{"namespace":"ns","entity":"e","attribute":"k"},"path":"/x"}),
        json!({"op":"belief_append"}),
    ] {
        let mut t = good.clone();
        let e = inbox(&mut t, n, json!({"version":1,"command":command}));
        assert!(run(&mut t, &[e]).is_err());
        assert_eq!(t.files[STATE], good.files[STATE]);
    }
}

#[test]
fn claim_edge_byte_namespace_bounds_refuse_overflow() {
    // Claim count.
    let mut l = Ledger::new();
    for i in 0..MAX_CLAIMS {
        l.append(claim(
            &format!("c{i}"),
            "ns",
            &format!("e{i}"),
            "",
            "k",
            "v",
            1,
        ))
        .unwrap();
    }
    assert_eq!(
        rejected_direct(&mut l, claim("over", "ns", "eo", "", "k", "v", 1)),
        Reject::CapacityExceeded {
            limit: "claims".into()
        }
    );
    // Edge count: each claim adds MAX_EDGES_PER_CLAIM conflict edges.
    let mut l = Ledger::new();
    for i in 0..4 {
        l.append(claim(
            &format!("t{i}"),
            "ns",
            "e",
            &format!("i{i}"),
            "k",
            "v",
            1,
        ))
        .unwrap();
    }
    let mut hit = None;
    for i in 0..(MAX_EDGES / 4 + 4) {
        let mut c = claim(&format!("x{i}"), "ns", "f", &format!("j{i}"), "k", "v", 1);
        c.conflicts_with = (0..4).map(|t| format!("t{t}")).collect();
        let before = l.len();
        match l.append(c) {
            Ok(()) => assert_eq!(l.len(), before + 1),
            Err(r) => {
                hit = Some(r);
                break;
            }
        }
    }
    assert_eq!(
        hit,
        Some(Reject::CapacityExceeded {
            limit: "edges".into()
        })
    );
    let mut many = claim("many", "ns", "g", "", "k", "v", 1);
    many.conflicts_with = (0..=MAX_EDGES_PER_CLAIM).map(|i| format!("t{i}")).collect();
    assert_eq!(Ledger::new().append(many), Err(Reject::TooManyEdges));
    // Namespace count.
    let mut l = Ledger::new();
    for i in 0..MAX_NAMESPACES {
        l.append(claim("a", &format!("n{i}"), "e", "", "k", "v", 1))
            .map_or_else(
                |_| {
                    l.append(claim(
                        &format!("a{i}"),
                        &format!("n{i}"),
                        "e",
                        "",
                        "k",
                        "v",
                        1,
                    ))
                },
                Ok,
            )
            .unwrap();
    }
    assert_eq!(
        rejected_direct(&mut l, claim("zz", "extra", "e", "", "k", "v", 1)),
        Reject::CapacityExceeded {
            limit: "namespaces".into()
        }
    );
    // Serialized bytes: large claims hit the byte cap before the claim cap.
    let mut l = Ledger::new();
    let mut hit = None;
    for i in 0..MAX_CLAIMS {
        let mut c = claim(
            &format!("{i:0>60}"),
            &"n".repeat(60),
            &"e".repeat(120),
            &format!("{i}"),
            &"a".repeat(120),
            &"v".repeat(250),
            1,
        );
        c.source = "s".repeat(120);
        if let Err(r) = l.append(c) {
            hit = Some(r);
            break;
        }
        assert!(l.encode().len() <= MAX_LEDGER_BYTES);
    }
    assert_eq!(
        hit,
        Some(Reject::CapacityExceeded {
            limit: "bytes".into()
        })
    );
    assert!(l.encode().len() <= MAX_LEDGER_BYTES);
    assert!(Ledger::decode(&l.encode()).is_ok());
    assert!(Ledger::decode(&vec![b' '; MAX_LEDGER_BYTES + 1]).is_err());
}

#[test]
fn cash_out_claims_are_bounded_and_worst_case_replay_is_cheap() {
    let mut l = Ledger::new();
    for i in 0..MAX_CASH_OUTS {
        l.append(setpoint_for(&format!("s{i}"), &format!("e{i}")))
            .unwrap();
    }
    assert_eq!(
        rejected_direct(&mut l, setpoint_for("over", "eo")),
        Reject::CapacityExceeded {
            limit: "cash_outs".into()
        }
    );
    for i in 0..(MAX_CLAIMS - MAX_CASH_OUTS) {
        l.append(claim(
            &format!("p{i}"),
            "home",
            "plain",
            &format!("i{i}"),
            "k",
            "v",
            1,
        ))
        .unwrap();
    }
    assert_eq!(l.len(), MAX_CLAIMS);
    let started = std::time::Instant::now();
    assert_eq!(Ledger::decode(&l.encode()).unwrap(), l);
    assert!(started.elapsed().as_secs() < 5);
}
fn setpoint_for(id: &str, entity: &str) -> Claim {
    let mut c = claim(id, "home", entity, "t", "setpoint", "20", 1);
    c.cash_out = Some(CashOut {
        entity: None,
        entity_id: None,
        attribute: None,
        check: Check::IntRange { min: 15, max: 25 },
    });
    c
}

#[test]
fn overflow_at_guest_level_refuses_and_stays_committed() {
    let (mut h, mut n) = (host(), 0);
    for i in 0..MAX_CLAIMS {
        let c = claim(&format!("c{i}"), "ns", &format!("e{i}"), "", "k", "v", 1);
        appended(append(&mut h, &mut n, &c));
        if i % 64 == 0 {
            // keep inbox rows bounded in size by construction; nothing to assert
        }
    }
    let before = state_claims(&h);
    assert_eq!(before.len(), MAX_CLAIMS);
    assert!(matches!(
        rejected(append(
            &mut h,
            &mut n,
            &claim("over", "ns", "eo", "", "k", "v", 1)
        )),
        Reject::CapacityExceeded { .. }
    ));
    assert_eq!(state_claims(&h), before);
}

#[test]
fn belief_commands_leave_existing_snapshots_byte_compatible() {
    // A wake with no belief command never writes a `beliefs` key.
    let (mut h, mut n) = (host(), 0);
    let e = inbox(
        &mut h,
        n,
        json!({"version":1,"command":{"op":"query","text":"x","limit":1}}),
    );
    run(&mut h, &[e]).unwrap();
    n += 1;
    let state: Value = serde_json::from_slice(&h.files[STATE]).unwrap();
    assert!(state.get("beliefs").is_none());
    let out: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    assert!(out.get("beliefs").is_none());
    // Mixed batch: query and belief commands in one wake keep their replies apart.
    let a = inbox(
        &mut h,
        n,
        json!({"version":1,"command":{"op":"belief_append","claim":claim("a", "ns", "e", "", "k", "1", 1)}}),
    );
    let r = inbox(
        &mut h,
        n + 1,
        json!({"version":1,"command":{"op":"belief_resolve","query":q("ns", "e", None, "k")}}),
    );
    run(&mut h, &[a, r]).unwrap();
    let out: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    assert_eq!(out["beliefs"].as_array().unwrap().len(), 2);
    assert_eq!(out["replies"].as_array().unwrap().len(), 0);
}
