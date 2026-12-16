# Offline recorded host Score results

This opt-in module consumes explicitly supplied host `result_json` bytes from
`crates/coglet-llm/src/decide.rs`, not a provider response or journal wrapper.
Records are caller assertions, not authentic proof: the format has no request ID.
The caller must retain original requests/order, establish candidate association,
and recheck freshness, legality, consent, grants and effect checks separately.
Selection grants no authority, calls no host/provider, and performs no effect.

`decode_recorded_score` and `route_recorded_score` validate the full structural
record and one named Score against an `OrderedScore`. Unselected answers are
structurally checked only. A decoded projection retains original byte-exact level
order and refuses reuse with different labels/order. Score ordinal, never argmax,
selects the caller-owned value even when distribution masses tie. Confidence equal
to threshold selects; lower confidence explicitly falls back. Backend failures
are supplied as `Err(AnswerError::Backend)`, never invented success bytes.

`select_recorded_candidates` takes complete legal options, weighted Score terms,
and exactly one explicitly named record per option. Record order is irrelevant;
missing, extra or duplicate associations refuse. Each record must cover exactly
the term names; all answers including losing candidates and zero-weight terms
validate before selection. It composes existing weighted-score math (ordinal
normalized to integer millionths, explicit direction, checked weights/products).
Equal exact composite ratios return `Selection::Abstain` independent of order.
No input is mutated, candidate value cloned or callback invoked.

Reader bounds (local SDK limits, not wire/ABI changes): 1 MiB before UTF-8/JSON,
depth 8, 32,768 nodes, 255 members per object, 1,024 decoded UTF-8 bytes per
key/string, 1..32 answers, question names 1..256 bytes. Serde escaped-string
scratch is bounded by the byte ceiling. Scales use existing 2..255 unique labels
of 1..1,024 bytes. Legal options use the existing 2..255 bound; ranking terms
are 1..32. Thresholds/masses/confidence are integer millionths 0..1,000,000;
distributions cover all original labels exactly once and sum to 1,000,000.
Usage fields accept unsigned 64-bit integers but grant no spending rights.
Unknown/missing envelope, usage or selected-answer fields, duplicate decoded keys
at any depth, trailing data, invalid UTF-8, arrays/null/bools, negative/floating/
nonfinite/overflow numbers and wrong kinds refuse. No normalization or rounding
of JSON numbers occurs. Refusals expose no partial selection.

Run the offline real-format fixture example (hand-authored, not provider proof):

```sh
cargo run --locked -p coglet-guest-rust --example recorded_score
cargo test --locked -p coglet-guest-rust --test recorded_score
```

This is only the bounded guest SDK slice of
[typed decisions](../../docs/ideas/typed-decisions-system-one.md); broader #349
remains open. No new transport, ABI, dependencies or default integration.
