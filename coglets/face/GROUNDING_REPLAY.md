# Recorded grounding replay

Run from the repository root:

```sh
cargo run --locked --manifest-path coglets/face/Cargo.toml --example grounding_replay -- coglets/face/fixtures/grounding_replay.json
cargo test --locked --manifest-path coglets/face/Cargo.toml --test grounding_replay_cli --test grounding
cargo test --locked --manifest-path coglets/face/Cargo.toml --example grounding_replay
```

This example calls `coglet_face::wake` with caller-recorded context values and
ordered event batches. It does not implement a second grounding algorithm. The
fixture asks which destination, repeats the same question without another chat
proposal, then resumes with the explicitly offered typed answer `South`.

## Input

One JSON object contains `config` (the existing Face projection configuration)
and `batches`. Each batch contains required `step`, `logical_time`, `seed` and
`events` fields. Events use the existing guest `Event` representation. Steps must
strictly increase; logical time and seed are recorded inputs, not sampled clocks.
An optional positive `refuse_emit` ordinal injects an emit refusal within that
wake for rollback testing. Unknown recording/batch fields fail. Event payload
validation and source/sequence/grounding decisions remain Face's own; a
well-formed but stale or unoffered answer is ignored, not treated as a CLI error.

The file is opened read-only; there is no output-path argument, input overwrite,
installed state, adapter connection or hidden initial state. Replay starts with
only the supplied projection config in a private in-memory filesystem. It feeds
the recorded events directly to Face, not through a synthesized inbox adapter.
The recorded source strings are untrusted assertions, not authentication,
producer provenance, grants or execution authority. A replay can demonstrate
what Face would project for these assertions, not that an authenticated producer
sent them.

## Output and transactions

On success, stdout is JSONL, one row per committed wake: `step`, projected
`status` and `question` (null before a report), `proposed_actions`, and
`state_digest`. Status/question come from Face's persisted projection. Proposed
presentation actions may contain `face.hud`, `face.deck`, `face.chat`, or
`speech.speak_chunk`. Even speech actions are only serialized proposals: no audio
is played and no speech, work, provider, timer, log, or async read is dispatched.
Other host operations/actions are refused. No provider configuration is installed.

Each wake runs in a fresh private overlay. Successful writes/actions commit
together; refusal drops both partial writes and preceding accepted emits. A
failed replay returns nonzero and exactly `grounding replay failed` on stderr,
without payloads, paths, or any stdout report, including earlier successful
wakes. All input batches are structurally validated before replay and all rows
are buffered before stdout. An output-device write failure can, as with any CLI,
leave a partial stream; stdout is not an atomic filesystem destination.

The `fnv1a64:` digest is a deterministic non-cryptographic drift checksum of the
committed virtual filesystem, including config. Paths are lexically ordered;
each path and value is framed by its unsigned 64-bit little-endian byte length.
It is not a signature, collision-resistant proof, state admission or authority.
Sequence/step fences change state even when the projected question is unchanged;
compare matching wakes across identical replays, not adjacent digests.

## Finite bounds

Before JSON allocation the read is capped at 262,145 bytes and inputs over
262,144 bytes fail. JSON parsing retains serde's recursion limit. This total byte
cap also bounds allocations during decoding; decoded recordings allow at most
32 batches, 32 events per batch, 8,192 serialized bytes per event and 2,048
serialized bytes of config. Logical times leave space for Face's 30,000,000-unit
presentation deadline. Face retains its existing validation and state limits.

Each wake permits at most 512 host operations and 128 recorded actions, each
bounded to 65,536 encoded bytes before decoding. Only the existing state and
projection snapshot paths are writable, bounded to 32,768 and 65,536 bytes
respectively. The final report buffer refuses growth past 2,097,152 bytes before
extending. These are local example limits, not wire/ABI or Face semantic changes.

The subprocess suite covers the named grounded/ask-once/resume/stale-answer,
refusal, malformed-final-batch and deterministic-replay cases; the example unit
test checks that a refused wake leaves the prior virtual files unchanged. This
is an offline inspection slice of the L9 idea, not L8 routing, application work
execution, a real-adapter qualification, or completion of the broader proposal.
