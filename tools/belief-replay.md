# Caller-operated Python belief replay

An offline utility for one explicit caller-exported timed ledger and a bounded
sequence of transactions/queries. It uses the shipped
`coglet_surface.belief_ledger.BeliefLedger`, not the operation Ledger or the
namespaced guest belief API. No Hub tables, runtime integration, authority,
authentication, truth inference, provider calls, callbacks, network or clock reads
are added. This is a small opt-in part of the
[proposed idea](../docs/ideas/discern-preserve-at-write-and-belief-ledgers.md), not
completion of that idea.

## Run

From the repository root with Python 3.11+ and the Surface SDK dependencies
installed (`python3 -m pip install -e sdk/surface-python pytest`):

```sh
PYTHONPATH=sdk/surface-python python3 tools/belief_replay.py request.json
PYTHONPATH=sdk/surface-python python3 tools/belief_replay.py - --output new-report.json < request.json
PYTHONPATH=sdk/surface-python python3 -m pytest tools/tests/test_belief_replay.py
```

The positional input is a caller-selected existing file or `-` (stdin). Default
output is stdout; `--output` exclusively creates a new file, mode 0600 subject to
the caller's umask. Existing files, symlinks and the input itself are never
replaced. No directories or sidecars are created. Keep reports private: they
contain caller plaintext values, sources and check/result strings. Do not feed
secrets or production/user data to an untrusted environment.

## Exact request format (version 1)

All objects have exactly the fields listed below, including nullable fields.
Duplicate, unknown or missing fields refuse the request. Arrays preserve order;
all strings are Unicode encoded as UTF-8, not executable expressions.

- Request: `{"version":1,"initial":SNAPSHOT,"operations":[OP,...]}`.
- SNAPSHOT: the SDK's `{"version":1,"batches":[BATCH,...]}` plaintext snapshot.
  Empty history is `{"version":1,"batches":[]}`. Reload uses the SDK's public
  `reload` API, which revalidates every initial transaction.
- BATCH: `{"observations":[OBS,...],"edges":[EDGE,...],"cash_out":[RESULT,...]}`.
- OBS: `{"id":STRING,"entity":STRING,"predicate":STRING,"value":STRING,
  "source":STRING,"observed_at":TIME,"verified":null}`. Non-null `verified`
  is exactly `{"check":STRING,"expected":STRING}`.
- EDGE: `{"from":STRING,"to":STRING,"relation":RELATION,"effective_at":TIME}`.
  RELATION is exactly `Supersedes`, `Refutes` or `Conflicts`.
- RESULT: `{"claim":STRING,"check":STRING,"result":STRING}`.
- OP is one of:
  - `{"op":"append","batch":BATCH}`
  - `{"op":"resolve","entity":STRING_OR_NULL,"predicate":STRING,"at":TIME}`
  - `{"op":"diagnostic","at":TIME}`

TIME is an integer in 0 through 18446744073709551615 inclusive, never a boolean
or floating-point number. Identity is exact and case-sensitive; a null or empty
resolve entity explicitly abstains, rather than guessing aliases.

Limits (inclusive): 2 MiB input bytes, checked by reading at most limit+1 before
UTF-8 decoding; 32 operations; 16 MiB encoded report including its final newline.
Invalid UTF-8, lone surrogate strings, non-JSON constants, numeric overflow,
trailing non-whitespace data and excessive nesting refuse. SDK limits also apply:
256 cumulative observations, 512 edges, 4096 results, 1 MiB serialized snapshot,
128 UTF-8 bytes per ID/entity/predicate/source/check, 4096 per value, 1024 per
expected/result. Strings are nonempty except the explicit empty resolve identity.
Arrays within each batch cannot exceed the corresponding SDK count limit.
These are bounded data/serialization limits, not a strict heap-size guarantee.

## Output and refusal semantics

The entire request is parsed, schema/type/field/record bounds validated, the
initial ledger reloaded, all operations replayed and the full report encoded and
size-checked before any output is published. There is no streaming partial report.
No input is ever mutated. Output is compact UTF-8 JSON plus one newline:

`{"version":1,"initial":SNAPSHOT,"operations":[REPORT,...],"final":SNAPSHOT}`

Every REPORT contains zero-based `index`, `op`, and complete SDK `before` and
`after` snapshots. Snapshots use SDK canonical serialization/order, not the
caller's original JSON whitespace. Append additionally contains `accepted` and
`error` (null on success, otherwise a fixed SDK error kind). Resolve contains
`resolution` with `abstain` (null, `IdentityRequired`, `NoEvidence`, or `Conflict`),
`candidates` (sorted IDs), and `observations` (all agreeing active provenance).
Diagnostic contains `density:{"conflicting":N,"active":D}`: the exact SDK rational
vertex density, not pair count or a rounded percentage. Empty density is 0/0.

Well-formed append transactions that the SDK refuses (e.g. missing cash-out,
failed cash-out, duplicate IDs, empty mutation, missing endpoints, cycles,
cumulative capacity overflow) are recorded as `accepted:false`. Their complete
before/after snapshots are identical; replay continues from that exact prior
ledger. A report containing such expected refusals still exits 0.

Malformed requests, invalid initial history, malformed operation/batch fields,
per-record bounds violations or oversized reports instead exit 2 with no stdout,
no new output file and the fixed stderr `belief-replay: request refused` plus
newline. No rejected payload or SDK error detail is printed. Output I/O failures
exit 2 with fixed `belief-replay: output refused`; a newly created file is removed
on a write failure. Existing output is retained unchanged. OS interruption,
process termination, filesystem durability and downstream stdout write failures
are not a transactional persistence guarantee; callers own storage and delivery.
Argument/help usage is argparse's ordinary interface, outside the JSON protocol.
Identical requests on the same SDK produce byte-identical reports, independent of
wall time. The final snapshot can be explicitly selected by the caller as a new
request's initial ledger; nothing automatically persists or adopts it.

## Worked conflicting-write → abstain → explicit supersession

Save this as `request.json` and run the command above:

```json
{
  "version": 1,
  "initial": {"version": 1, "batches": []},
  "operations": [
    {"op":"append","batch":{"observations":[
      {"id":"a","entity":"lamp:1","predicate":"color","value":"red","source":"caller:one","observed_at":1,"verified":null}
    ],"edges":[],"cash_out":[]}},
    {"op":"append","batch":{"observations":[
      {"id":"b","entity":"lamp:1","predicate":"color","value":"blue","source":"caller:two","observed_at":2,"verified":null}
    ],"edges":[],"cash_out":[]}},
    {"op":"resolve","entity":"lamp:1","predicate":"color","at":2},
    {"op":"diagnostic","at":2},
    {"op":"append","batch":{"observations":[],"edges":[
      {"from":"b","to":"a","relation":"Supersedes","effective_at":2}
    ],"cash_out":[]}},
    {"op":"resolve","entity":"lamp:1","predicate":"color","at":2},
    {"op":"diagnostic","at":2}
  ]
}
```

Operation 2 abstains with `Conflict` and candidates `["a","b"]`; operation 3 has
`conflicting:2,active:2`. After explicit supersession, operation 5 returns `b`
with its original `caller:two` provenance, no abstention; operation 6 has
`conflicting:0,active:1`. Both original observations remain in the final history.
The later timestamp did not silently win: only the explicit edge retired `a`.

## Cash-out and limitations

See the [SDK contract](../sdk/memory/BELIEF.md) for proposed-state cash-out and
logical-time semantics. Every new verified observation requires a matching
same-batch check/result, even if immediately retired. Previously verified claims
need matching results unless explicitly retired anywhere in the full proposed
history, including future-effective retirement. Conflict does not waive a check.
Caller strings are compared by the SDK; they are never imported, evaluated,
executed, fetched or treated as proof of truth/freshness. Source labels are not
authenticated provenance. Reads reflect the full currently declared logical
history, not an append-time knowledge cutoff. Contradiction density diagnoses
conflict only; it grants no authority and performs no automatic resolution.
