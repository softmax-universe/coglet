//! Shared local Swift/Rust vectors, not a wire or runtime contract.
use coglet_fast_loop_reference::attention::{Attention, Fragment, Input, Limits};
use serde_json::{Value, json};

#[test]
fn swift_common_attention_vectors_match() {
    let mut a = Attention::new(
        Limits {
            recent_us: 24_000_000,
            recent_bytes: 512,
            recent_tokens: 512,
            recent_max: 24,
            notes_max: 3,
            note_bytes: 64,
            note_tokens: 64,
        },
        Fragment {
            text: "SYSTEM\n".into(),
            tokens: 7,
        },
        Fragment {
            text: "PRESENCE\n".into(),
            tokens: 9,
        },
    )
    .unwrap();
    let rows: Vec<Value> = serde_json::from_str(include_str!(
        "../../../sdk/surface-swift/Fixtures/attention-vectors.json"
    ))
    .unwrap();
    for row in rows {
        let input: Input = serde_json::from_value(row["input"].clone()).unwrap();
        let output = a.apply(row["at"].as_u64().unwrap(), input).unwrap();
        assert_eq!(serde_json::to_value(output).unwrap(), row["output"]);
        let (text, tokens) = a.prompt();
        assert_eq!(text.as_bytes(), row["prompt"].as_str().unwrap().as_bytes());
        assert_eq!(tokens, row["tokens"].as_u64().unwrap());
        assert_eq!(json!(a.recent_sequences()), row["recent"]);
        assert_eq!(
            json!(a.notes().iter().map(|n| n.generation).collect::<Vec<_>>()),
            row["notes"]
        );
    }
}
