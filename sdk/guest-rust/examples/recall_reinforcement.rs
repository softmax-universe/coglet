// Run: cargo run --locked -p coglet-guest-rust --example recall_reinforcement
use coglet_guest_rust::recall_reinforcement::{DAY_MS, Kind, Snapshot, batch_touch, initialize};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Both IDs have already been authorized by the caller. Metadata is not a grant.
    let before = Snapshot {
        clock_ms: 0,
        records: vec![
            initialize("meeting", Kind::Episode, 1000, false, 0)?,
            initialize("promise", Kind::Fact, 1500, true, 0)?,
        ],
    };
    // Retain serialized inputs for offline replay. No storage is performed here.
    let recorded = serde_json::to_vec(&before)?;
    let decoded: Snapshot = serde_json::from_slice(&recorded)?;
    // Selection is not use. The caller explicitly decides this episode was used.
    let used = vec!["meeting".to_string()];
    let after = batch_touch(&before, &used, 7 * DAY_MS, 1000)?;
    assert_eq!(after, batch_touch(&decoded, &used, 7 * DAY_MS, 1000)?);
    assert_eq!(before.records[0].uses, 0);
    assert_eq!(after.records[0].uses, 1);
    assert_eq!(after.records[1], before.records[1]);
    // Caller may now persist `after` atomically with its own use event.
    println!("{}", serde_json::to_string(&after)?);
    Ok(())
}
