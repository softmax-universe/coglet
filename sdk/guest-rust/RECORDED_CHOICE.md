# Recorded Choice bytes (opt-in)

Import `coglet_guest_rust::recorded_choice::RecordedChoiceMenu` to route existing
host `coglet-llm::decide::Journal::replay_bytes` result JSON through `LegalMenu`.
This is a local adapter, not a new ABI, provider binding or request API.

```rust
use coglet_guest_rust::{
    decision::{LegalMenu, Probability, Selection},
    recorded_choice::RecordedChoiceMenu,
};
struct Candidate { destination: &'static str } // no Clone required
let candidates = [("wait", Candidate { destination: "here" }),
                  ("east", Candidate { destination: "east" })];
let menu = LegalMenu::new(&candidates).unwrap();
let bytes = br#"{"answers":{"move":{"kind":"choice","choice":"east",
    "probabilities":{"wait":200000,"east":800000},"confidence":800000}},
    "usage":{"input_tokens":0,"cost_microunits":0}}"#;
match menu.select_recorded_choice("move", Ok(bytes), Probability::new(800_000).unwrap()) {
    Selection::Selected(value) => {
        assert!(std::ptr::eq(value, &candidates[1].1));
        assert_eq!(value.destination, "east");
    }
    Selection::Fallback(reason) => panic!("unexpected {reason:?}"),
}
```

Required invariant: the caller correlates these bytes with the original request,
recording, menu, seed/context and freshness, and independently checks candidate
legality and grants before executing any effect. Matching a question name is not
proof of that association. Usage metadata is required but neither authorizes
spend nor triggers it. No candidate is cloned, reconstructed or called.

The adapter accepts exactly one named Choice answer. Names are 1..=256 UTF-8
bytes, records at most 1,048,576 bytes before parsing. All fields are required;
unknown/duplicate fields (including decoded duplicate map keys), wrong kinds,
wrong names, multiple answers, non-integer or out-of-range mass/confidence,
missing/extra distribution labels and non-exact sums refuse as Malformed.
Labels are exact UTF-8 bytes; there is no normalization. Menu construction keeps
the existing 2..=255 entries and 1..=1024-byte label limits.

Integer millionths are preserved, with no normalization, rounding or tolerance.
The chosen label need not be the argmax and confidence need not equal its mass.
Threshold equality selects. Backend, Malformed, UnofferedChoice and LowConfidence
remain explicit fallbacks, even at a zero threshold. Pass backend errors as
`Err(AnswerError::Backend)` without private error text. The caller must explicitly
choose a baseline/escalation policy; no default selection or retry occurs.
