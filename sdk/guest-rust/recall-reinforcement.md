# Caller-owned recall reinforcement

The opt-in `coglet_guest_rust::recall_reinforcement` module initializes metadata
and explicitly reinforces used records. This is a bounded offline SDK phase of
[#382](https://github.com/softmax-universe/coglet/issues/382), not full memory
acceptance or issue closure.

Run the [executable example](examples/recall_reinforcement.rs):

```sh
cargo run --locked -p coglet-guest-rust --example recall_reinforcement
cargo test --locked --manifest-path sdk/guest-rust/Cargo.toml --test recall_reinforcement
```

`initialize(id, kind, weight_permille, pinned, now_ms)` returns new metadata:
an episode starts at one day, a fact at four days, scaled by weight/1000,
floored and clamped to 1ms through ten years. Weight must be 1..=100,000.
Creation and last-use timestamps equal injected logical time; uses start at zero.
Pinned records have the same initial stability.

`batch_touch(&snapshot, &touch_ids, now_ms, forgetfulness_permille)` returns a
new snapshot in input order. The caller chooses explicit use IDs; selection alone
never increments use. The caller must retain the returned snapshot clock, even
with no touches or no records. Time may stay equal but cannot regress. When
assembling a snapshot after initialization, retain the prior clock and enforce
unique IDs; complete assembled state is checked by `batch_touch`.

All records, even unused or pinned records, must have valid unique IDs, valid
weight, stability 1ms..=ten years and timestamps ordered
`created_ms <= last_used_ms <= snapshot.clock_ms <= now_ms`. IDs are 1..=128
UTF-8 bytes without control characters. Both record and touch-ID counts are
bounded by 2048 inclusive; duplicate/unknown touches refuse the entire operation.
No input is mutated, and no partial output is returned on refusal. Output clone
size and validation work are bounded by these limits (BTreeSet lookup).

Forgetting uses the existing local SDK integer FSRS curve, not floating point:

    elapsed = min(u64::MAX, (now-last_used) * forgetfulness / 1000)
    chance = floor(sqrt(floor(81*s*10^12 / (81*s + 19*elapsed))))
    next_s = min(3650 days, floor(s * (1,000,000 + 15*(1,000,000-chance)) / 1,000,000))

Forgetfulness is 0..=1,000,000; zero prevents fading. An unused one-day episode
has chance 546,711 ppm after ten days, not 500,000 ppm. Pinned chance is always
1,000,000 ppm: explicit touches still update last use and saturating u32 uses,
but do not grow stability. Each separate same-time batch can count another use;
there is no implicit event deduplication. Growth is capped at ten memory-years.

## Limitations and caller obligations

- Authorize the entire input before calling. IDs, pinning and metadata confer no
  access authority; this helper does not infer readers, witnesses or groups.
- No provider, embeddings, network, storage, ambient clock, global state, sweep,
  rendering, automatic recall, or prompt injection is supplied. Keep text and
  other caller-owned data separately; selected text remains untrusted data.
- Persist the new snapshot and use event transactionally in the caller's storage.
  Returning a new value is not a durable commit. Replaying an older caller
  snapshot cannot be detected; monotonicity is enforced relative to supplied state.
- Serde serialization is for offline local replay, not a frozen wire/ABI or an
  authorization envelope. Apply decoder byte limits before deserializing untrusted
  bytes; typed validation bounds processing, not upstream allocation.
- Selection and reinforcement are intentionally separate. To use another local
  selection helper, explicitly map `id`, `weight_permille`, `pinned`,
  `last_used_ms`, `stability_ms` plus caller-owned text/tags; reinforce only the
  IDs the caller actually used. The replay test exercises this with serialized
  inputs and the existing offline local selection implementation.
