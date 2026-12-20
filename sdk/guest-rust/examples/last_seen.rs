//! Run: cargo run --locked -p coglet-guest-rust --example last_seen
//! Also builds for wasm32-wasip1. No host, provider, network or clock required.
use coglet_guest_rust::last_seen::{Diff, LastSeenTable};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The caller supplies only observations it is already authorized to use.
    // Keep this table in caller-owned state between guest invocations; this
    // utility neither persists it nor obtains observations or reader identity.
    let mut history = LastSeenTable::default();
    let recorded = [
        ("alice", Some("full"), 0),
        ("bob", Some("empty"), 1),
        ("alice", Some("empty"), 2),
        ("alice", Some("empty"), 3),
        ("alice", None, 4),
        ("alice", None, 5),
        ("alice", Some("full"), 6),
    ];
    let mut changes = Vec::new();
    for (reader, state, event_sequence) in recorded {
        if let Some(change) = history.look(reader, "chest", state, event_sequence)? {
            changes.push(change); // Caller decides if/how to render; never injected.
        }
    }
    assert_eq!(
        changes,
        vec![
            Diff {
                thing: "chest".into(),
                was: "full".into(),
                now: Some("empty".into())
            },
            Diff {
                thing: "chest".into(),
                was: "empty".into(),
                now: None
            },
        ]
    );
    assert_eq!(history.len(), 2);
    Ok(())
}
