# Trusted-local router publication builder

`coglet_hub::build` implements the ADR-0018 publication seam on ADR-0031
filesystem patches and ADR-0035 tree identity. It adds no wire method, actor
authority, promotion bypass or coglet-key access. The operator/saga supplies
its authenticated UID, admitted operation ID, current grants and real runtime
boundaries. Initial installation only: base is absent, generation is positive.

## Protected source and profiles

`Target.source_root` is a protected plain-filesystem directory, not a repository,
URL or caller-supplied path. The request pins `source_tree` using the shared
code-tree oracle. Source enumeration/reads use directory custody and reject
symlinks, stale hashes and non-plain entries. The source tree is bounded to
256 files, 1 MiB and depth 8; individual WAT/manifest/module limits are 64 KiB.
No source build scripts, hooks or arbitrary shell recipes run.

The finite `integer-WAT-v1` profile requires independently reviewed source,
manifest and exact compiled-output SHA-256 pins. Its locked WAT compilation
and identity transform exclude floats/SIMD/ambient WASI and are **not** general
ADR-0003/R3 or M3 replay qualification. There is no permissive fallback.
The separate protected R3 profile verifies authenticated CI evidence and exact
transform/gate artifacts before rewrite/admission; local integer-profile tests
do not qualify that route or substitute for paired-architecture artifacts.
See `src/build/r3.rs` and the original core acceptance ledger for its gates.

## Custody and signing

- `Builder::compile` and `Candidate::sign_and_retain` are blocking local APIs.
  Invoke them under the service's bounded blocking executor, not a Tokio reactor.
- Target/profile/delegation objects are protected provisioning, not socket
  request authority. Only final publication receives the router key. No build
  API accepts a coglet private key.
- The signed delegation must bind its referenced ID, router, coglet and device,
  explicitly allow `manage.patch`, remain unexpired and match current Authority.
  Missing clock, revoked/changed delegation or unqualified evidence fails closed.
- The resulting tree retains source files, `manifest.json`, `bin/step.wasm`,
  policy and canonical `build/provenance.cbor` version 2.0 with `source_tree`.
  The full recipe/toolchain lock is retained by digest in the build service
  (`Store::build_evidence(recipe_sha256)`), not duplicated as `/code/build/recipe.lock`
  in NEW publications. Its digest remains in the signed provenance; exact recipe,
  policy, transform and original/output bytes commit with the artifact and audit.
  R3 additionally retains its digest-addressed evidence manifest. Historical
  publications recover byte-for-byte, including any embedded recipe: no retained
  signed patch is compacted or re-signed during retrieval. This removes the known
  lock-file overhead from local applied attestation, not a general guarantee that
  every legal code tree fits the unchanged 65536-byte producer reply bound.
  Oversized retained admissions still refuse that bounded interface.
- Preflight uses the actual `Patch::prepare` rules under a disposable NON-router
  identity: paths, revision, executable and closed provenance are verified.
  The router key signs the final complete canonical patch only inside retention
  custody, after current publication authority is checked on the SAME Store
  transaction. The check is repeated immediately before signing, after R3 work.
- Artifact patch bytes, signed metadata, exact reproduction inputs/evidence,
  intent digest and audit commit in the existing Store's one SQLite transaction.
  Retried UID/operation IDs recover exact retained bytes. Changed intent conflicts;
  retrieving old custody never renews effect authority. No second router store.
- Limits include 1 MiB encoded metadata, 64 MiB encoded patch, 64 artifacts and
  128 MiB aggregate retained artifact payload. Quota/audit failure returns no
  artifact. Retained rows resist UPDATE/DELETE/REPLACE; there is no eviction.
  Logical quotas do not claim to bound physical SQLite/WAL overhead.

The saga retrieves retained custody before rebuilding after restart and checks
current enrollment, exact actor/ticket/method grants, delegation, promotion policy,
base/generation and kill state before every new effect. Publication does not
prove an applied/running runtime. See [operator saga](operator-saga.md).
The existing promotion owner retains stage-2-before-stage-3 and ONE qualified
Unforged ref-store adapter; this migration adds neither that adapter nor its
qualification or a second store.

## Named tests and boundaries

`tests/build.rs` includes
`real_pinned_integer_fixture_compiles_with_exact_provenance`,
`verified_fixture_is_signed_and_restart_returns_identical_artifact`,
`stale_wrong_or_non_plain_source_trees_are_denied`,
`current_generation_delegation_requires_manage_patch_method`,
`final_publication_authority_is_checked_inside_retention_transaction`,
`retained_artifact_cannot_be_replaced_with_sql_replace`, and
`artifact_and_audit_rollback_together_then_exact_retry_succeeds`.
These exercise real compilation, current patch signatures, subprocess retained
custody, authority and storage negatives; they are not full router conformance.

```sh
cargo build --locked -j2 -p coglet-transform --bins
cargo test --test promotion --locked -j2 -p coglet-hub  -- build::
cargo test --test promotion --locked -j2 -p coglet-hub  -- operator_saga::
cargo clippy --locked -j2 -p coglet-hub --all-targets -- -D warnings
```

Both transform executables must match the source before interpreting R3 denials.
The full workspace/native/platform/hosted-CI/independent-review/merge-queue gates
for [ADR-0031](../../docs/adr/0031-manage-port-and-filesystem-patches.md) remain separate.
