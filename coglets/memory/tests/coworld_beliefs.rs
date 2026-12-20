use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory_guest::coworld::{Memory, Write, belief::*, guest};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Clone, Default)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
    fail: bool,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no effects")
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert!(
            [guest::CONFIG, guest::STATE].contains(&p),
            "inbox must use bounded reads"
        );
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        assert_eq!(p, "/data/inbox.jsonl");
        assert!(limit <= 65537 || (offset == 0 && limit == 1024 * 1024 + 1));
        Ok(self.files.get(p).map(|bytes| {
            let start = usize::try_from(offset).unwrap().min(bytes.len());
            bytes[start..bytes.len().min(start + limit)].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert_eq!(p, guest::STATE);
        if self.fail {
            return Err(HostError::ResourceExhausted);
        }
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
fn command(h: &mut Overlay, n: u64, payload: Value) -> Event {
    let source = format!("coglet:{}", "a".repeat(64));
    let id = format!("{n:032x}");
    let event = json!({"source":source,"seq":n,"logical_time":n,"kind":"memory.command","payload":payload,"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":source,"event":event});
    let bytes = h.files.entry("/data/inbox.jsonl".into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"source":source,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap()
}
fn run(h: &mut Overlay, events: &[Event]) -> Result<(), HostError> {
    let mut staged = h.clone();
    guest::wake(&mut Context::new(&mut staged, 0, 0, 0), events)?;
    *h = staged;
    Ok(())
}

fn state(h: &Overlay) -> Value {
    serde_json::from_slice(&h.files[guest::STATE]).unwrap()
}
fn send(h: &mut Overlay, payload: Value) -> Value {
    let n = h
        .files
        .get(guest::STATE)
        .map(|_| state(h)["next_index"].as_u64().unwrap())
        .unwrap_or(0);
    let e = command(h, n, payload);
    run(h, &[e]).unwrap();
    state(h)["replies"][0].clone()
}
fn write(h: &mut Overlay, write: Value) -> Value {
    let rev = h
        .files
        .get(guest::STATE)
        .map(|_| state(h)["memory"]["revision"].as_u64().unwrap())
        .unwrap_or(0);
    send(
        h,
        json!({"method":"memory.write","coworld":"arena","expected_revision":rev,"write":write}),
    )
}
fn setup() -> Overlay {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    h
}
fn observation(id: &str, value: &str, at: u64) -> Observation {
    Observation {
        id: id.into(),
        entity: "device:7".into(),
        predicate: "location".into(),
        value: value.into(),
        source: format!("sensor:{id}"),
        observed_at: at,
        verified: None,
    }
}
fn batch(observations: Vec<Observation>) -> Batch {
    Batch {
        observations,
        ..Batch::default()
    }
}
fn transaction(h: &mut Overlay, batch: Batch) -> Value {
    write(h, json!({"kind":"beliefs", "batch":batch}))
}
fn query(h: &mut Overlay, entity: Option<&str>, at: u64) -> Value {
    send(
        h,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"belief","entity":entity,"predicate":"location","at":at}}),
    )
}
fn memory(h: &Overlay) -> Memory {
    serde_json::from_value(state(h)["memory"].clone()).unwrap()
}
fn supersede() -> Batch {
    Batch {
        edges: vec![Edge {
            from: "b".into(),
            to: "a".into(),
            relation: Relation::Supersedes,
            effective_at: 3,
        }],
        ..Batch::default()
    }
}
#[test]
fn conflicting_observations_preserve_both_sources_and_abstain() {
    let mut h = setup();
    assert!(
        transaction(&mut h, batch(vec![observation("a", "kitchen", 1)]))
            .get("error")
            .is_none()
    );
    assert!(
        transaction(&mut h, batch(vec![observation("b", "office", 2)]))
            .get("error")
            .is_none()
    );
    assert_eq!(
        query(&mut h, Some("device:7"), 2)["value"],
        json!({"kind":"abstain","reason":"conflict","ids":["a","b"]})
    );
    let m = memory(&h);
    assert_eq!(
        m.beliefs().observations(),
        &[
            observation("a", "kitchen", 1),
            observation("b", "office", 2)
        ]
    );
    assert_eq!(
        query(&mut h, None, 2)["value"]["reason"],
        "identity_required"
    );
    assert_eq!(
        query(&mut h, Some("other-device"), 2)["value"]["reason"],
        "no_evidence"
    );
    assert_eq!(
        query(&mut h, Some("device:7"), 1)["value"]["observations"],
        json!([observation("a", "kitchen", 1)])
    );
    assert_eq!(
        send(
            &mut h,
            json!({"method":"memory.query","coworld":"arena","query":{"kind":"belief_density","at":2}})
        )["value"],
        json!({"active":2,"conflicting":2})
    );
}
#[test]
fn explicit_supersession_resolves_without_deleting_history() {
    let mut h = setup();
    transaction(
        &mut h,
        batch(vec![
            observation("a", "kitchen", 1),
            observation("b", "office", 2),
        ]),
    );
    assert!(transaction(&mut h, supersede()).get("error").is_none());
    assert_eq!(
        query(&mut h, Some("device:7"), 3)["value"]["observations"],
        json!([observation("b", "office", 2)])
    );
    assert_eq!(
        query(&mut h, Some("device:7"), 2)["value"]["reason"],
        "conflict"
    );
    assert_eq!(memory(&h).beliefs().observations().len(), 2);
    assert_eq!(memory(&h).beliefs().edges(), supersede().edges);
}
#[test]
fn failed_cash_out_preserves_revision_and_checkpoint_bytes() {
    let mut h = setup();
    let mut a = observation("a", "kitchen", 1);
    a.verified = Some(Verification {
        check: "sensor-check".into(),
        expected: "kitchen".into(),
    });
    let mut initial = batch(vec![a]);
    initial.cash_out.push(CashOut {
        claim: "a".into(),
        check: "sensor-check".into(),
        result: "kitchen".into(),
    });
    assert!(transaction(&mut h, initial).get("error").is_none());
    let mut m = memory(&h);
    let before = m.encode().unwrap();
    let mut failed = batch(vec![observation("b", "office", 2)]);
    failed.cash_out.push(CashOut {
        claim: "a".into(),
        check: "sensor-check".into(),
        result: "office".into(),
    });
    assert!(
        m.write(
            "arena",
            1,
            Write::Beliefs {
                batch: failed.clone()
            }
        )
        .is_err()
    );
    assert_eq!(m.encode().unwrap(), before);
    assert_eq!(m.revision(), 1);
    // A bound refusal advances the inbox, but not the memory checkpoint or revision.
    assert_eq!(transaction(&mut h, failed)["error"], "command_refused");
    assert_eq!(memory(&h).encode().unwrap(), before);
    let checkpoint = h.files[guest::STATE].clone();
    // A runtime persistence failure rolls back the entire staged wake.
    h.fail = true;
    let mut replacement = supersede();
    replacement.observations.push(observation("b", "office", 2));
    let e = command(
        &mut h,
        2,
        json!({"method":"memory.write","coworld":"arena","expected_revision":1,"write":{"kind":"beliefs","batch":replacement}}),
    );
    assert!(run(&mut h, &[e]).is_err());
    assert_eq!(h.files[guest::STATE], checkpoint);
}
#[test]
fn wrong_coworld_and_stale_revision_refuse_without_mutation() {
    let mut h = setup();
    transaction(&mut h, batch(vec![observation("a", "kitchen", 1)]));
    let mut m = memory(&h);
    let bytes = m.encode().unwrap();
    for (scope, rev) in [("other", 1), ("arena", 0)] {
        assert!(
            m.write(
                scope,
                rev,
                Write::Beliefs {
                    batch: batch(vec![observation("b", "office", 2)])
                }
            )
            .is_err()
        );
        assert_eq!(m.encode().unwrap(), bytes);
        assert_eq!(
            send(
                &mut h,
                json!({"method":"memory.write","coworld":scope,"expected_revision":rev,"write":{"kind":"beliefs","batch":batch(vec![observation("b", "office", 2)])}})
            )["error"],
            "command_refused"
        );
        assert_eq!(memory(&h).encode().unwrap(), bytes);
    }
    assert!(
        m.resolve_belief("other", Some("device:7"), "location", 2)
            .is_err()
    );
    assert!(m.belief_density("other", 2).is_err());
    assert_eq!(
        send(
            &mut h,
            json!({"method":"memory.query","coworld":"other","query":{"kind":"belief_density","at":2}})
        )["error"],
        "command_refused"
    );
}
#[test]
fn duplicate_inbox_wake_does_not_reapply_transaction() {
    let mut h = setup();
    let e = command(
        &mut h,
        0,
        json!({"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"beliefs","batch":batch(vec![observation("a", "kitchen", 1)])}}),
    );
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let bytes = h.files[guest::STATE].clone();
    run(&mut h, &[e]).unwrap();
    assert_eq!(h.files[guest::STATE], bytes);
    assert_eq!(memory(&h).revision(), 1);
    assert_eq!(memory(&h).beliefs().observations().len(), 1);
}
#[test]
fn legacy_snapshot_without_beliefs_reencodes_identically() {
    // Literal pre-feature bytes, not generated by the new serializer.
    let bytes = br#"{"version":1,"coworld":"arena","revision":0,"world":{"voxels":[],"ground":null,"structures":[],"containers":[],"landmarks":[]},"skills":[]}"#;
    let m = Memory::decode(bytes, "arena").unwrap();
    assert_eq!(m.encode().unwrap(), bytes);
    assert!(m.beliefs().observations().is_empty());
    assert_eq!(
        m.resolve_belief("arena", Some("device:7"), "location", 0)
            .unwrap()["reason"],
        "no_evidence"
    );
}
#[test]
fn reopen_and_replay_reproduce_resolution_and_state_bytes() {
    let mut h = setup();
    transaction(
        &mut h,
        batch(vec![
            observation("a", "kitchen", 1),
            observation("b", "office", 2),
        ]),
    );
    transaction(&mut h, supersede());
    let m = memory(&h);
    let bytes = m.encode().unwrap();
    assert_eq!(
        Memory::decode(&bytes, "arena").unwrap().encode().unwrap(),
        bytes
    );
    let expected = query(&mut h, Some("device:7"), 3);
    let checkpoint = h.files[guest::STATE].clone();
    let mut reopened = Overlay {
        files: h.files.clone(),
        fail: false,
    };
    assert_eq!(
        query(&mut reopened, Some("device:7"), 3)["value"],
        expected["value"]
    );
    let mut replay = setup();
    transaction(
        &mut replay,
        batch(vec![
            observation("a", "kitchen", 1),
            observation("b", "office", 2),
        ]),
    );
    transaction(&mut replay, supersede());
    assert_eq!(query(&mut replay, Some("device:7"), 3), expected);
    assert_eq!(replay.files[guest::STATE], checkpoint);
    // Reload validates SDK history, not just cached observations.
    let mut corrupt = state(&h);
    corrupt["memory"]["beliefs"]["batches"][1]["edges"][0]["to"] = json!("missing");
    assert!(serde_json::from_value::<Memory>(corrupt["memory"].clone()).is_err());
}
