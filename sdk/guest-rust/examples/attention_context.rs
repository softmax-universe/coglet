//! Run: cargo run --locked -p coglet-guest-rust --example attention_context
//! Pure guest-compatible helper usage, with no provider or persistence operation.
use coglet_guest_rust::attention_context::*;

fn fragment(text: &str) -> Fragment {
    // Recorded accounting, not an estimate or a hidden tokenizer call.
    Fragment {
        text: text.into(),
        tokens: 1,
    }
}
fn main() -> Result<(), Error> {
    let limits = Limits {
        note_count: 1,
        ..Limits::default()
    };
    let mut context =
        AttentionContext::new(&limits, &fragment("system\n"), &fragment("present\n"))?;
    let recorded = [
        (
            0,
            Operation::Event {
                id: 1,
                fragment: fragment("heard hello\n"),
            },
        ),
        (
            1,
            Operation::Note(Note {
                id: 1,
                from_us: 0,
                through_us: 1,
                fragment: fragment("greet\n"),
            }),
        ),
        (
            2,
            Operation::Event {
                id: 2,
                fragment: fragment("new question\n"),
            },
        ),
        (
            3,
            Operation::Note(Note {
                id: 2,
                from_us: 2,
                through_us: 3,
                fragment: fragment("answer\n"),
            }),
        ),
    ];
    let mut archive_candidates = Vec::new();
    for (logical_us, operation) in &recorded {
        archive_candidates.extend(context.apply(*logical_us, operation)?.evicted_notes);
    }
    // Return these to an explicitly authorized caller archival path if desired.
    // This example keeps them in caller-owned memory and performs no writes.
    assert_eq!(archive_candidates.len(), 1);
    assert_eq!(archive_candidates[0].id, 1);
    assert!(context.recent().is_empty());
    assert_eq!(context.context().text, "system\npresent\nanswer\n");
    let mut replay = AttentionContext::new(&limits, &fragment("system\n"), &fragment("present\n"))?;
    for (time, operation) in &recorded {
        replay.apply(*time, operation)?;
    }
    assert_eq!(context, replay);
    println!(
        "context={} bytes, {} supplied tokens; {} explicit archive candidate",
        context.context().text.len(),
        context.context().tokens,
        archive_candidates.len()
    );
    Ok(())
}
