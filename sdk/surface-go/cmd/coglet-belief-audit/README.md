# coglet-belief-audit

Offline audit of an explicit, existing Surface Go v1 belief snapshot. This
executable calls `surface.ReloadBeliefLedger`, `Resolve` and
`ContradictionDensity`; it does not implement a second ledger, run verification
checks, infer identity, select a newest winner, or change runtime memory.

From `sdk/surface-go`:

```sh
go run ./cmd/coglet-belief-audit --snapshot snapshot.json --queries queries.json
go test ./cmd/coglet-belief-audit -count=1
```

Both arguments name regular local files; stdin and directory/device inputs are
not supported. The snapshot is exactly the existing SDK `Snapshot()` format:
all fields, including arrays and nullable `verified`, must be present. Historical
batches are replayed and validated, not flattened into their final state.

`queries.json` is a nonempty JSON array of at most 16 complete objects:

```json
[
  {"entity":"device","predicate":"state","at":2},
  {"entity":"device","predicate":"state","at":3},
  {"entity":"","predicate":"state","at":3}
]
```

`entity` and `predicate` are exact UTF-8 strings of at most 128 bytes. An empty
entity explicitly requests `IdentityRequired`; an empty predicate is invalid.
`at` is an unsigned 64-bit integer logical time supplied by the caller, never a
wall clock. Unknown, duplicate, case-folded, missing and mistyped fields, invalid
Unicode (including lone escaped surrogates), trailing JSON and noninteger,
negative or overflowing times are refused.

One JSON object is written to stdout, with `results` in query order. Each result
contains:

- `query`: the exact decoded query;
- `abstain`: `null` on resolution, otherwise the SDK's `IdentityRequired`,
  `NoEvidence`, or `Conflict`;
- `supporting_ids`: byte-sorted agreeing active observation IDs (empty on
  abstention);
- `candidates`: byte-sorted active candidate IDs on conflict, otherwise empty;
- `ledger_density`: exact integer `conflicting` and `active` counts across the
  **whole ledger** at that query's time, not only the requested key. These are
  counts of vertices, not pairs, scores, confidence or a new float policy.

Values, sources and verification payloads are not included in output. Successful
output still contains caller-selected identities and supporting/candidate IDs;
keep it private as appropriate. Attribution and recorded verification are not
authentication or fresh truth. An unresolved conflict remains an abstention
until the recorded graph explicitly retires a claim; retiring its successor
does not resurrect the old claim.

Local inclusive limits: 1 MiB snapshot (plus all existing SDK count/string
limits), 64 KiB query file, 16 queries, 4 MiB encoded output. All files and query
shapes are validated before processing; all results are encoded and bounded
before the single stdout write. Input errors produce no stdout and a fixed
non-payload stderr diagnostic with exit 1; usage errors use exit 2. As with any
CLI, a downstream stdout device failure can interrupt the final write. No files
are written, and there are no model/provider, dispatch, credential, or network
operations. The caller must supply stable files (no concurrent writers).

Named subprocess tests cover temporal conflict/supersession, typed abstention,
historical replay verification, no resurrection/stable order, malformed late
queries and snapshots, limits, Unicode and argument privacy. Every invocation
also verifies unchanged SHA-256 hashes of both inputs. This is only the recorded
snapshot audit slice of the broader preserve-at-write/belief-ledger idea, not a
Hub memory integration or completion of that proposal.
