# Offline retention sweep diagnostic

`coglet-retention` is an opt-in, standalone Cargo binary, automatically discovered
without library or manifest changes. It uses the public `retention_decay` APIs.
It is not a service, production integration, authorization check, authenticated
export verifier, or ADR-0048 memory index mutation. It never deletes memory,
reinforces use, calls an embedding/provider/network API, reads credentials, or
obtains time from a clock. Only explicitly selected input is read; nothing is
written to disk. IDs in successful output are caller data, not diagnostic logs.

## Run

From the repository root:

```sh
cargo build --locked -p coglet-surface-rust --bin coglet-retention
cargo test --locked -p coglet-surface-rust --test retention_cli
# Export/prepare your own input file; inspect stdout without overwriting it.
target/debug/coglet-retention input.json
```

Exactly one positional input path is required. There are no environment settings,
stdin mode, automatic discovery, or default clock values. To save output, use a
caller-selected NEW file and shell noclobber (ordinary `>` can truncate an input
before this program starts):

```sh
(set -C; target/debug/coglet-retention input.json > new-report.json)
```

On validation refusal stdout is empty, exit status is 1, and stderr contains one
fixed payload-free line. A shell-created report may consequently be empty. The
program buffers and validates the whole result before stdout; an OS write error
or interrupted process can still leave partial transport output. It makes no
filesystem atomic-publication/durability claim and never replaces existing files.

## Exact input

A UTF-8 JSON object with exactly these required fields (field order is irrelevant):

```json
{"now":100,"page_size":1,"records":[
  {"id":"episode-a","kind":"episode","weight":1,"last_use":0,"pinned":false},
  {"id":"fact-b","kind":"fact","weight":1,"last_use":0,"pinned":false},
  {"id":"pinned-c","kind":"episode","weight":1,"last_use":0,"pinned":true}
]}
```

`now` and each `last_use` are finite nonnegative floating-point memory-days,
including any caller-applied forgetfulness scaling. `weight` is finite and
strictly positive. `kind` is exactly `episode` or `fact`; insertion initializes
stability through the SDK (episode weight, fact four times weight). `pinned` is
a required boolean. `id` is a nonempty string, at most 128 UTF-8 bytes, with no
control characters. IDs are unique and preserved without normalization.

Input is capped at 1,048,576 bytes including whitespace, by reading at most one
byte beyond that cap BEFORE JSON decoding. There are at most 4,096 records
(empty is allowed). `page_size` is an integer in 1..=4096 and counts examined
rows, not faded hits. All bounds are inclusive. No text/content field is accepted.
Unknown/missing/duplicate fields, positional objects encoded as arrays, duplicate
IDs, invalid UTF-8, malformed JSON, nonfinite/out-of-range numbers, integer
overflow, trailing non-whitespace data, invalid times/weights/IDs and SDK
arithmetic overflow are refused. Counts are checked after bounded decoding.

The entire dataset must be evaluable at `now >= last_use` for every row, even
pinned rows. Pinning does not bypass SDK validation. Empty input still validates
`now` and `page_size`. There is no caller-selected threshold.

## Exact output

One compact UTF-8 JSON object followed by newline, capped at 4,194,304 bytes
including newline, with these fields in this order:

- `now`: supplied memory-day value.
- `faded_threshold`: always `0.25` (the SDK's `FADED_THRESHOLD`).
- `records`: evidence sorted in ascending ID byte-lexicographic order. Each
  object has `id`, initialized `stability`, `last_use`, `pinned`, and computed
  `retention`. No text or arbitrary payload is emitted.
- `pages`: all sweep pages, in order. Each object has `ids` (proposed faded IDs),
  `examined` (rows examined), and `next_after` (last examined ID when rows remain,
  otherwise null). Pages use the unchanged table/time and the public SDK sweep.
  They include pages with zero faded hits; empty input has one empty terminal
  page. The cursor is evidence of SDK pagination, not a live-store capability.

Only retention STRICTLY BELOW 0.25 is proposed; equality is retained. Pinned
records return retention 1 and are never proposed. Reading/sweeping does not
modify any record or mark it used. All computations, initialization, ordering
and sweep selection use SDK APIs, not an alternative decay algorithm.

## Loss boundaries and limitations

This format initializes records; it is NOT an exact persisted-table restoration
format. Reinforcement/use history, already-reinforced stability, text, embeddings,
provenance, ACLs, namespaces, links, consolidation, and live index state are not
represented. Callers must not treat reconstructed initialization as a faithful
replay of omitted use events. No inference about reader authority, export
completeness, evidence authenticity, or safe deletion follows from a report.
It is only an offline diagnostic and a partial aid for idea #382, not completion
of memory recall/forgetting or a change to any frozen contract.

Finite nonnegative time and positive stability still may overflow arithmetic;
the SDK's fallbacks/refusals and floating-point semantics are preserved. Repeated
runs of identical input on the same platform produce byte-identical reports;
there is NO cross-platform bitwise floating-point promise. Allocation failure,
input streams that never complete, OS failures, and process interruption are
not recoverable validation errors. Use caller-owned finite exports and keep the
input fixed during inspection. No live memory is opened or mutated.
