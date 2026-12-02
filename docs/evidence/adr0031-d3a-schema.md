# ADR0031 D3a — current router schema, retained artifact closure

Source `6a0b55669f3301686a9103f31d3ad03464aa2623` plus visible negative-control
spelling `e0edf5321bdcb163149c0b5b99b82d391acd676e`; affected lock closures
`6f069201bbe4124458318dfa7522e12d05c4d57b`. Observed on worker-a2.
PR235 remains OPEN+DRAFT, no merge/deploy/whole-card clearance.

## Delivered boundary

Removed proto and reference router dependencies on the entire historical hub0
type/codec package. Live profile encoding, framing/transfer schema, target and
Authority rule validation now use current types exclusively. The Authority helper
no longer recognizes retired methods through its old-schema fallback. This is not
an old alias: dated signed delegation projection remains its existing independent
verify-original-first path.

Retained ref authentication and original build records need only a 14-rule schema
closure, not a second wire/type universe. New **private** historical_artifact module
accepts only the two retained artifact roots. Internal graph helpers cannot be
selected at its entry point. Nodes were copied exactly from pinned snapshot
1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01, including original names/literals.
No request/delegation/method/reply/transfer/ABI roots are included. No signed bytes,
SQL/WAL rows, hash meanings, scopes, receipts or accepted artifacts are rewritten.
Strict deterministic CBOR decode rejects noncanonical/trailing/out-of-profile data;
closed required historical build fields and exact Wasm output digest remain.
Ref verification still requires the selected signer/purpose and strict Ed25519.
No new wire/authority/recovery API is exposed.

New tests cover live Authority current-method acceptance and retired-method refusal,
private artifact root allowlist, exact graph cardinality, required/unknown fields,
old/current build version disjointness, path/ref/purpose/pin/hex shapes, uint64
boundary, noncanonical map encoding and trailing bytes. Existing authentic signed
vectors, every bounded bundle-validator negative, four mixed-root authentication
and stale-history tests execute through their existing targets.

## Real execution and failures retained

Portable commands, UTC start/end, exact source, host, exit and per-target parsed
counts are `adr0031-d3a-schema/status.json`; totals and all-file hashes are
summary.json and sha256.json. **RUST_TEST_THREADS=1**, no product deadline changes.

| Exact code e0 command | Result |
|---|---|
| full proto package `--no-fail-fast` |158PASS/0FAIL/1ignored/0filtered,35summaries |
| runtime LIB default / native-engine |167 / 200PASS,0FAIL/ignore/filter |
| full hub+CLI+mock packages |233PASS/0FAIL/3ignored/0filtered,56summaries |
| strict all-target Clippy proto/runtime/hub/CLI + native runtime |exit0 EACH |
| fmt/diff |exit0 |
| BOTH transform binaries and current common peer build |exit0 |
| SAME independently signed raw-iroh common `--installed --tail` corpus |50 unique cases EACH reference/mock,0skip; identical complete inventories |

Common route remains synthetic Engine + independent mock, not native execution or
daemon-death proof. Runtime library is not runtime PACKAGE qualification. Existing
helper ignores remain unchanged. Earlier native553/package and daemon proofs are
retained evidence, not rerun as part of this slice.

Failures are preserved, not presented as passes:
- New Authority negative control ran RED on the original old-schema fallback.
- First full consumers invocation used stale transform executables after recovering
  the newer source on this worker and failed R3 predicates. Rebuilt BOTH real
  transform binaries; complete consumers then passed, and passed again on e0.
  No transform or production authorization change was made to obtain a pass.
- A foreground tool killed the serial driver after420s during consumers. Its full
  prior proto/default/native library terminal successes remain; incomplete
  consumer snapshot is separately named INCOMPLETE, never qualification. No
  driver/Cargo survived before a fresh full consumer target and remaining checks.
- Common first invocation lacked its parent scratch directory (setup ENOENT,
  zero cases). Created the directory; actual complete corpus passed. Failed log
  remains separate. No skipped case or swallowed assertion.

## Dependency closure qualification

Actual tracked inventory is20 independent lockfiles, NOT stale five/eight counts.
Six include proto/router in their package closure and were refreshed with FULL
`cargo metadata --offline`, then independently executed FULL `--locked --offline`.
No `--no-deps`. Their commands/exits/package+resolve-node counts/stdout hashes are
metadata-status.json; original census is d3-lock-census.json. Current proto/hub
package metadata was asserted to have no direct historical-types dependency.
Five nested locks changed; root already changed with source. The runtime-probe
lock was additionally stale: full resolution truthfully restores its missing
runtime/FS/engine/historical dependencies. That does NOT remove runtime's pin.
Unchanged unrelated Unforged bridge and absent real sibling are not claimed
qualified here. Full all-affected closure must be repeated after final D3 deletion.

## Independent scope review

Separate execution sa-0-8002eaa9 APPROVE exact6a0; new separate execution
sa-0-f1e6b865 APPROVE exacte0. Each independently compared every closure node with
the pinned original using jq and audited original-byte canonical/authentication
custody. No Cargo or runtime tests were run by either reviewer; parent serial
execution above is the test evidence. These are D3a-only approvals, NOT final
whole-PR approval or deployment clearance. e0 differs from6a0 only in retaining
literal retired-method spelling in a negative test so the forbidden census stays
honest, rather than hiding a match with string concatenation.

Separate execution sa-0-a54bc1dc APPROVE exact6f069201 lock-only delta;
independently checked all five lock diffs, actual manifests, six full metadata
counts+stdout SHA256s and retained dependency relationships. No existing package
version/checksum changed; four registry additions match the unchanged root lock.
This is a lock-closure approval relying on prior e0 source review, not whole PR.

## Precise next gate

D3b: remove runtime/coglet-db/Unforged-driver historical type pin and ultimately
whole coglet-types-hub0 crate. Preserve private version-specific old ABI/DB/archive
validation and exact immutable record bytes; current-only substitution must not
silently admit historical public input or discard historical recovery. Profile
codec/hash_upgrade/journal/database paths still need their bounded historical
readers. No live old Git transport/mutator should return. Then remove remaining
obsolete Git control-plane dependency/subprocess surfaces after genuine retained
artifact authentication has a compliant representation, preserving current patch
fence/unknown-attempt/detached custody and Git-tree state hashing.

Original forbidden grep now158lines/34files (one explicit new negative-control
match); **NONEMPTY**. No D acceptance claim. Unsupported C2 lifecycle interpretation
and prior Mac/enrollment-reset UNKNOWNs remain OPEN, not fixed by passing serial
runs. E remains full unfiltered workspace/native PACKAGE, paired-architecture real
artifacts, exact-head hosted failure diagnosis+requiredCI, exactFINAL independent
WHOLE-card approval, native merge queue and main ancestry. Keep draft.
