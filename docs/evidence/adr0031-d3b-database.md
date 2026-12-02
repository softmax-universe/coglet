# ADR0031 D3b1 — database historical schema pin retirement

Source `9fa84b69d1dddf9f1e504032ca3b99c0bdfa040a`, regression pin
`410e493`, final slice/locks `2549b812e090f8be5d222b5fc6f1fe6c459a0a94`.
PR235 stays DRAFT / DO NOT MERGE OR DEPLOY. This is a DB dependency subgate,
not completion of D3b runtime migration or whole-card acceptance.

## Change and custody

Removed coglet-db's dependency on the whole historical generated-types package.
Its private historical_record module admits only a fixed database step-record
root, using current deterministic CBOR and an exact **43-rule transitive closure**
of the original schema. No selectable rule API or historical public completion
path was introduced. The closure contains only required ABI/common/database
expressions, including nested calls and their replies; it is not a router or
adapter protocol catalog.

Both the parent and independent reviewers extracted the original schema from
`1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01:crates/coglet-types/src/generated.rs`
and recursively compared every node:43 reachable/43 retained, no missing/extra/
changed expressions. Portable verifier and actual result are committed here.
A regression test pins the exact schema SHA256, retaining identity after the
whole historical snapshot is deleted. Original schema literals/names are not
renamed or normalized.

Only historical stored-record decode and historical abort-overlay encode were
redirected. Canonical bytes and original value/hash inputs remain unchanged;
current public completion and public abort still require version1.1. Private
stored recovery preserves version0.2, original prepared decision bytes, artifact
bytes and prepared_record_hash. Existing Surface02 validation-only projection
is unchanged; projections are not persisted or hashed. No SQL/WAL/archive or
fixture bytes were changed, and no old wire, delegation or mutation API returned.

## Actual serial qualification

Final source/lock head2549b812, worker-a3, RUST_TEST_THREADS=1. Every command,
UTC start/end, terminal exit, host, exact head, raw-log digest and per-target
counts are in `adr0031-d3b-database/status.json`; aggregate summary and hashes
are separately committed. No simultaneous Cargo/source mutation occurred.

| Named command/target | Executed result |
|---|---|
| full coglet-db package `cargo test --locked -j2 -p coglet-db --no-fail-fast` |84PASS/0FAIL/0ignored/0filtered |
| runtime LIB default / native-engine |167 / 200PASS,0FAIL/ignore/filter |
| runtime database_archive + database_service + state_hash default |8+0+1 PASS; database_service correctly feature-disabled, NOT qualification |
| same three targets with native-engine |8+42+1 PASS,0FAIL/ignore/filter |
| strict all-target Clippy db+runtime default; runtime native-engine |exit0 EACH |
| fmt / diff |exit0 EACH |

New tests cover original golden-byte roundtrip, all required root fields,
unknown/nested-invalid fields, current/wrong versions, uint64 boundaries,
non-shortest/trailing CBOR, closure root isolation and exact digest. Existing
`legacy_decision_is_rejected_before_public_completion_persists_anything`,
`legacy_prepared_crash_recovery_preserves_bytes_and_abort_hashes`,
`stored_legacy_validation_rejects_unknown_fields_and_bad_hashes`,
`stored_historical_surface02_record_keeps_bytes_and_public_paths_reject_it`,
`crash_during_recovery_publication_is_idempotent` and real SQLite backup/reopen/
restore/death cases all run within full84. Native database_service42 includes
actual WAMR commit/recovery/replay. These are not new cogletd-death or full runtime
PACKAGE claims; existing daemon/B4 proofs remain retained, not rerun here.

First exploratory full DB84 and pre-pin serial run also passed, retained separately.
Initial offline metadata failed on this worker's absent cross-platform/cache
packages, NOT on fabricated dependency closure. Real locked cargo fetch populated
those caches. Initial nested failures and complete final metadata results remain
separate; no dependency versions/checksums were changed to make resolution pass.

Actual tracked census20 independent lockfiles; SIX contain coglet-db: root,
Factory, sim/native, Unforged proof driver, proof prepare and visualizer native.
All six FULL offline and FULL locked+offline metadata closures exit0, matching
package/resolve-node counts and output digests; no --no-deps. Each resolved DB
package is asserted not to depend on historical-types. Root edge removed in source;
five nested locks remove that same edge, Factory additionally removes its now-
unreachable historical-types package. Actual Unforged bridge execution is NOT
claimed by proof-driver metadata. Other historical dependencies remain explicit.

## Independent scoped review

Separate session sa-0-2db5a596 APPROVE exact9fa84b6 after comparing original
closure/codec semantics and historical/public boundaries. Its nonblocking advice
to pin expression identity became410e493. New independent separate session
sa-0-51d0c870 APPROVE exact2549b812, independently checking the closure/pin,
all six lockfile diffs and recorded metadata evidence. Neither reviewer ran
Cargo or modified repository source; parent execution above supplies tests.
Neither approval is whole-PR235 approval.

## Next gate, unchanged acceptance

NEXT D3b2: retire runtime's old `coglet-types` alias and driver's remaining pin,
then remove the whole snapshot crate. Do not simply point runtime's old alias at
current types: profile_codec's generic non-Surface02 fallback, build-record
fallback, historical ABI/DB readers, old lifecycle request custody and historical
40-digit code identity still need bounded, private version-specific validation.
Retain hash_upgrade scopes/projections, exact original WAL checksums/DB bytes,
unknown-attempt/detached fences and authenticated signed root/intermediate code.
`inspect_runtime_roots.py` inventories affected schema roots without changing them.
Live admission must use current rules, not an old-schema fallback. Then retire
obsolete Git artifact/dependency/subprocess representations with compliant
historical custody; accepted filesystem Git-tree hashing stays.

Forbidden original grep still158lines/34files NONEMPTY; D is NOT done. C2
unsupported-lifecycle interpretation, prior enrollment/Mac UNKNOWNs and E full
workspace/native PACKAGE/real cross-architecture artifacts/current-head hosted
failure diagnosis/requiredCI/exact-FINAL independent WHOLE-card review/native
merge queue/main ancestry remain OPEN. No grants, spend gates, review gates,
acceptance or sole integration ownership changed.
