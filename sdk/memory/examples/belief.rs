//! Run: cargo run --locked -p coglet-memory --example belief
use coglet_memory::belief::*;

fn main() {
    let old = Observation {
        id: "observation:1".into(),
        entity: "device:42".into(),
        predicate: "room".into(),
        value: "kitchen".into(),
        source: "local-log:1".into(),
        observed_at: 10,
        verified: Some(Verification {
            check: "room-consistency-v1".into(),
            expected: "consistent".into(),
        }),
    };
    let mut ledger = Ledger::new();
    // The embedding application computed this result deterministically against
    // the proposed state. This is not an SDK sensor check or executable callback.
    ledger
        .append(Batch {
            observations: vec![old],
            edges: vec![],
            cash_out: vec![CashOut {
                claim: "observation:1".into(),
                check: "room-consistency-v1".into(),
                result: "consistent".into(),
            }],
        })
        .unwrap();
    let new = Observation {
        id: "observation:2".into(),
        entity: "device:42".into(),
        predicate: "room".into(),
        value: "hall".into(),
        source: "local-log:2".into(),
        observed_at: 20,
        verified: None,
    };
    let breaking = Batch {
        observations: vec![new.clone()],
        edges: vec![],
        cash_out: vec![CashOut {
            claim: "observation:1".into(),
            check: "room-consistency-v1".into(),
            result: "inconsistent".into(),
        }],
    };
    assert_eq!(
        ledger.append(breaking),
        Err(Error::CashOutFailed("observation:1".into()))
    );
    ledger
        .append(Batch {
            observations: vec![new],
            edges: vec![Edge {
                from: "observation:2".into(),
                to: "observation:1".into(),
                relation: Relation::Supersedes,
                effective_at: 20,
            }],
            cash_out: vec![],
        })
        .unwrap();
    assert!(matches!(
        ledger.resolve(None, "room", 20),
        Resolution::Abstain(Abstain::IdentityRequired)
    ));
    let Resolution::Belief(current) = ledger.resolve(Some("device:42"), "room", 20) else {
        panic!("explicit supersession should resolve");
    };
    assert_eq!(current[0].value, "hall");
    assert!(
        matches!(ledger.resolve(Some("device:42"), "room", 10), Resolution::Belief(v) if v[0].value == "kitchen")
    );
    assert_eq!(ledger.observations().len(), 2); // History and source IDs retained.
    let bytes = ledger.snapshot().unwrap(); // Persist locally using caller-owned I/O.
    assert_eq!(Ledger::reload(&bytes).unwrap().snapshot().unwrap(), bytes);
    println!(
        "current room: {}; preserved observations: {}; contradiction density: {} per 100",
        current[0].value,
        ledger.observations().len(),
        ledger.contradiction_density(20).per_100()
    );
}
