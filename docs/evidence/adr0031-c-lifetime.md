# ADR0031 C2: supported generation lifetime qualification

Historical execution record below retained unchanged. Its OPEN interpretation
was subsequently answered by the owning chat; see
[C2 custody follow-through](adr0031-c2-custody.md) for the ruling, complete
supported-path census, fail-closed custody repair and fresh exact-source gates.

Observed 2026-11-29T13:05:36+00:00 on hermes-worker-a3.
Source `4f89f41c1645924575ea26fdad923e63af6c9d88`, parent `8d2caab`.
Test-only increment; no production behavior or contract changes. PR235 remains
OPEN+DRAFT, no final CI/review/merge/deploy clearance.

## Executed gates

- `cargo test --locked -j2 -p coglet-proto --lib generation_lifetime`:
  **2PASS/0FAIL/0ignored/38filtered**, exit0 (`c2-unit-fixed.log`).
- `cargo test --locked -j2 -p coglet-runtime --test device_lifecycle generation_lifetime`:
  **1PASS/0FAIL/0ignored/46filtered**, exit0 (`c2-wire-installed-default.log`).
- Same runtime command with `--features native-engine`:
  **1PASS/0FAIL/0ignored/77filtered**, exit0 (`c2-wire-installed-native.log`).
- `cargo test --locked -j2 -p coglet-proto`: **149PASS/0FAIL/1ignored/0filtered**,
  35 outer summaries, exit0. The retained ignored patch_crash_child helper is
  explicitly invoked by its normal crash tests; no new ignore.
- `cargo clippy --locked -j2 -p coglet-proto -p coglet-runtime --all-targets -- -D warnings`
  and native runtime equivalent: exit0. `cargo fmt --all --check`, `git diff --check`: exit0.
- Separate-session review `sa-0-84aaefe3`, exact full source SHA above: **APPROVE**,
  no findings; reviewer independently ran both new store tests and the named real
  receiver test in default/native modes. This is scoped C2 approval, NOT final PR
  or whole-card approval. Routing was capability `class:deep`, no concrete pin.

## Meaningful oracles and limits

1. `generation_lifetime_survives_device_delegation_replacement_and_original_sql_reopen`:
   genuinely signed root generation41, actual `revoke_delegation`, higher signed
   replacement WITH changed device binding, close all owners and reopen original
   SQL. Old original ID cannot borrow new pins. New IDs generation40/41 fail
   before verifier, generation42 succeeds. Retains exact original request,
   signed bytes, device, authority pins and receipt. Store-only synthetic
   verifier/data-only Wasm, NOT wire/executable qualification or key rotation.
2. `generation_lifetime_uint64_exhaustion_fails_closed_after_authority_renewal_and_reopen`:
   root `u64::MAX`, actual signed renewal+original SQL reopen, new generations1/MAX
   refused with durable failed/conflict and unchanged MAX staging/watermark.
   No overflow or reset; synthetic verifier limit same as above.
3. `generation_lifetime_real_receiver_retains_cas_across_local_authority_renewal`:
   actual encrypted Session/production receiver/executable+manifest/provenance
   admission. Stage41, revoke/replace delegation, then revoke peer, null enrollment
   denied, actual invite/re-enrollment and local scope provisioning at a higher
   grant generation. Same pinned router/target/original SQL; no reprovision reset.
   Each handler reopen: original retry denied, receipt nondisclosing `not_found`,
   new40/41 terminal `failed/conflict/generation`, exact staging and original
   signed request/pins/receipt/audit unchanged, no private state. New42 applies,
   exact retry and poll survive reopen; preinstall status remains null. Actual
   install of42 under renewed authority, stop, original WAL reopen; installed
   current-base generation42 refuses unchanged, generation43 applies and survives
   another original WAL reopen with exact live tree+generation. No guest is run;
   native-feature build is not native-execution proof. Handler retirement is not
   daemon death. Prior distinct B1/changed-Wasm/tail death proofs remain retained.

Watermark oracle reads BOTH `proto_patch_staging` and `proto_patch_watermarks`,
parses uint64 and takes max: preinstall custody lives in staging, installed mirror
can independently retain a highwater. No SQL text/numeric signed-max shortcut.

## Retained development failures

Raw logs in sibling `adr0031-c-lifetime/`, with parsed summaries and SHA256 hashes
in summaries.json. Initial compile mistakes: Candidate has no operation_id field;
Env has no close method. Initial test oracle queried only installed highwater,
so no preinstall row; repaired to union of actual persisted highwaters. Wire
oracles initially expected permission_denied on receipt (production intentionally
maps original-method denial to not_found), then a typed error frame instead of
an admitted terminal failed receipt. Fixed oracles per receipt.rs:148-160 and
manage_patch_receiver result semantics, not production code. Earlier filename
`c2-wire-default-pass.log` contains a FAILURE and is not passing evidence; use
installed-default/native final logs only. No failed runs erased or aggregated green.

## C2 remaining interpretation (explicitly OPEN)

`spec/hub-protocol.md:374-377` prohibits reset on restart, uninstall/reinstall or
key rotation absent explicit reprovisioning. Lines81-87 put key provisioning and
device replacement under local operator authority. Actual exposed local operations:
Authority::replace_delegation/revoke_delegation, revoke_peer, issue_invite/enroll,
provision_scope; no uninstall/keyrotation/reset/reprovision lifecycle method was
found. This increment proves supported authority/device transitions, original
store lifetime and exhaustion; it does NOT qualify nonexistent uninstall/rotation
APIs. Original-owner interpretation request comment52783 remains OPEN, no human
or spend request, no waiver. Continue D source deletion while preserving this gap.

## Next D gate

Before-deletion original forbidden grep:182 matching lines/41 files (most are
historical policy vectors/hub0 schema). Preserve immutable historical artifact/WAL
bytes and genuine signed legacy root/intermediate verification. Remove obsolete
unreachable transport GitStream/FetchHandler/Session push+fetch API and runtime
handle_git/receiver_fetch first, retaining current ManageStream and original
recovery custody; then reduce legacy authority/store/recovery to bounded read-only
historical form, remove hub0 dual types/control dependencies, fix compliant names
and docs, require original ALL-crates grep EMPTY and actual nested lock closures.
D and unchanged E are NOT complete. Earlier pause/restart UNKNOWN and retained
Apple CI failures remain OPEN. No duplicate integration owner.
