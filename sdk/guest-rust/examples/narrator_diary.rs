//! Run with `cargo run --locked -p coglet-guest-rust --example narrator_diary`.
use coglet_guest_rust::narrator_diary::{
    CompletedRun, Error, FrozenRange, MAX_INPUT_BYTES, NarratorDiary, TRANSCRIPT_PRECEDENCE,
};

fn main() -> Result<(), Error> {
    let mut diary = NarratorDiary::new();
    diary.append(&CompletedRun {
        source_id: "builder".into(),
        run_id: "build-1".into(),
        sequence: 0,
        summary: "I opened a PR.".into(),
    })?;
    let selected = diary.freeze(0..1, 4096)?;
    let recorded_bytes = selected.to_bytes();
    let recorded_digest = selected.digest();
    let snapshot = diary.to_bytes(); // caller owns persistence; no IO here
    diary.append(&CompletedRun {
        source_id: "builder".into(),
        run_id: "build-2".into(),
        sequence: 1,
        summary: "I waited for CI.".into(),
    })?;
    let frozen = FrozenRange::from_bytes(&recorded_bytes)?;
    assert_eq!(diary.replay(&frozen)?.digest(), recorded_digest);
    let restored = NarratorDiary::from_bytes(&snapshot)?;
    assert_eq!(restored.freeze(0..1, MAX_INPUT_BYTES)?, frozen);
    // Keep the caller's own transcript separate and authoritative. No prompt is
    // built, no model called, and neither channel is silently merged or injected.
    let own_transcript = "The PR was opened; the work is not yet merged.";
    assert_ne!(frozen.entries()[0].summary, own_transcript);
    assert!(TRANSCRIPT_PRECEDENCE.contains("transcript is authoritative"));
    Ok(())
}
