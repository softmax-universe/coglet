# Offline hygiene recording replay

Run from the repository root:

```sh
cargo run --locked -p coglet-fast-loop --example hygiene_replay -- sdk/fast-loop/tests/fixtures/hygiene_replay.jsonl
cargo test --locked -p coglet-fast-loop --test hygiene_replay_cli --test hygiene
```

This example consumes a local UTF-8 JSONL recording through the existing
[`Think`](src/hygiene.rs) API. It never dispatches a tool (even a simulated one),
invokes a provider, or performs a live action. An admitted proposal is only a
decision, not an execution receipt. This is a bounded caller example, not a
recording of a live session or completion of the broader ARC/programs idea.

## Records

Each nonempty line must be one object with exactly the fields listed below.
Blank lines are invalid; a final newline is optional. The first record must be
`begin_think`. There are no implicit think/repair-turn boundaries.

| op | Other required fields | Operation |
| --- | --- | --- |
| `begin_think` | `budget`: u64 | Construct `Think::new(Budget::new(budget))`; clear accumulated reply. This is the only reset. |
| `thinking_charge` | `units`: u64 | `charge_thinking(units)` on the current think. |
| `tool_proposal` | `tool`: string, `args`: any JSON value (including explicit null) | `admit_tool(tool, args)` without dispatch. |
| `recall_count` | `count`: u64 | `recall` with count-only unit placeholders; no recall text is accepted. |
| `reply_chunk` | `chunk`: string | `check_reply` on the entire accumulated reply plus this chunk. |

Repair turns share the original budget, admitted-call history and stop latch.
Only successful reply checks commit the candidate chunk; a refused chunk leaves
both the gate state and accumulated reply unchanged. Stop is a successful terminal
decision; subsequent operations are withheld until an explicit `begin_think`.
Overlong reply candidates are submitted as a bounded over-limit sentinel so the
existing gate decides `stopped` versus `limit` without copying unbounded text.
Recall counts above the gate's 512-result limit use a 513-unit sentinel rather
than allocating count-sized buffers. No alternative hygiene algorithm is present.

Tool arguments retain the gate's integer-only profile: i64/u64 JSON numbers are
accepted; floating-point numbers (including `1.0`) are withheld as `invalid_call`,
not coerced. The existing canonical argument identity and refusal precedence win.
Invalid record structure/types, on the other hand, fail the entire replay.

## Output and bounds

One JSON object per input record, indexed from zero, reports `op`, `decision`,
`reason`, `used`, `calls`, `history_bytes`, `stopped`, and
`simulated_dispatches` (always zero). Stable decisions are `begun`, `charged`,
`admitted`, `found_nothing`, `found`, `continue`, `stop`, and `withheld`.
`reason` is null on success or one of the shipped refusal names in snake case:
`duplicate_tool`, `limit`, `invalid_call`, `budget`, `stopped`.
No tool name, argument, recall content, reply text, or input path is echoed.
Usage/count metadata is deliberately public output; it is not text redaction.

Input is capped at 1 MiB, 256 records, 16 KiB per record and 24 JSON container
levels before decoding. The gate independently bounds argument depth/nodes,
canonical call/history bytes, recall count and accumulated reply length (4096
bytes). A replay performs at most 256 bounded gate operations; budget values do
not cause work loops. Output is buffered and capped at 128 KiB. All parsing and
replay finish before stdout is written, so malformed tails (including invalid
UTF-8 or a late structural error) publish no partial stdout. OS write failures
can still interrupt final publication; this is not a filesystem transaction.
Failures exit 2 with a fixed `hygiene_replay: CODE` stderr line, never serde/OS
errors containing private payloads or paths. The CLI accepts exactly one path.

The subprocess tests exercise the actual built example and the public gate,
including duplicate proposals, shared repair budgets, streamed repetition,
refusal state, malformed tails, input bounds and metadata-only deterministic
output. They do not qualify Swift/Python/Go hygiene owners or any live tool path.
