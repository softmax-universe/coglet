# ADR-0031 D5c — filesystem projection and historical tar retirement

Original card remains incomplete. PR235 stays DRAFT / DO NOT MERGE OR DEPLOY.
This report qualifies two bounded source changes, not final E or whole-card CI.

## D5c1: remove unused repository log checkpoints

Source `50413e60a3c63045f364fdad4746a2a37ea66152`, base
`9e52a8d8765e382e540365d17d3e5add60716329`.

The whole-crate caller census found the old logs-only FS projection used only
by its own tests. Retire `coglet-fs/src/git.rs`, its module and public API. No
DiskStore, WAL, ABI hashing, current log stream or historical artifact bytes are
migrated. The independent Git SHA-256 tree oracle remains test-only.

Disposition before deletion:

| Prior test | Disposition under ADR-0031 |
|---|---|
| `git_crash_at_every_object_and_ref_point_selects_complete_old_or_new` | Retired Git-object/ref publication only; no replacement-PASS claim. Existing DiskStore crash matrices remain and freshly execute 21 replacement + 24 initial sites. Native current tail/death separately passes below. |
| `git_never_writes_private_or_code_objects_and_preserves_nested_names` | Retired export/object-store behavior; no Git object store remains. Current authorized tail/private nondisclosure is separately qualified, not mislabeled as this old export test. |
| `git_empty_logs_tree_and_same_content_are_deterministic` | Retired deterministic Git commits; ABI snapshot identity and independent process/hash oracle tests unchanged and freshly pass. |
| `git_symbolic_logs_ref_cannot_modify_an_unrelated_branch` | Retired ref mutation; there are no production FS refs or ref writes left. |
| `git_store_rejects_uninitialized_subdirectory_without_writing_parent` | Retired parent-repository discovery; no FS Git process/discovery remains. |
| `git_incompatible_log_name_is_rejected_before_snapshot_or_projection` | Required ABI case-insensitive `.git` component denial ported to `reserved_log_component_is_rejected_before_snapshot_or_checkpoint`: actual Snapshot negative, no durable publication, healthy ordinary-name control and exact content after DiskStore drop/reopen. |

Fresh full FS **31 PASS / 0 FAIL / 1 ignored helper**, explicit child exits
observed by crash parents; strict FS Clippy PASS. Full proto160, runtime libraries
173 default/206 native, native daemon tail2, strict affected all-target Clippy
both modes PASS. Commands/counts/log hashes/observation time in
[`adr0031-d5c1-fs/status.json`](adr0031-d5c1-fs/status.json).
Independent source-only scoped `sa-0-41d2281c` APPROVE binds source50413e6.

## D5c2a: remove historical Git archive subprocess, not its identity check

Exact fixed source `1db204e7399192de1fe780c731c1b372a36d8c40`; implementation
`a9b28d2` followed by independently requested identity-whitespace correction.

`validator/archive.rs` streams the historical default Git-tar serialization
into SHA-256 inside the existing isolated helper. It reproduces original commit
comment, timestamp/PAX overflow, regular/executable/directory modes, tree order,
USTAR prefix/PAX path choices, omitted empty-only subtrees and record padding.
The original signed `archive_sha256` remains the comparison target. No historical
SQL/WAL/request/audit/signature/bundle or frozen input is rewritten. It adds no
export, mutation, current admission or disclosure grant.

Strict Git fsck remains before serialization and contents export. Expanded tree
precharge and streamed byte cap remain. The helper's original CPU third now also
covers hashing; the old separate archive-process third stays unused. Memory,
wall-time, cancellation, descendant cleanup and disk custody are unchanged.
This is **not complete Git removal**: loose-object materialization and read-only
strict fsck still require retirement after equivalent integrity checks exist.

Five executed `historical_tar_*` tests include full bytewise comparisons against
actual Git, not canned hashes or relabeled current patches:

- `historical_tar_matches_real_git_paths_modes_pax_and_timestamps`: ordinary and
  executable files, Unicode, 99/100/101-byte names, 154/155/156-byte prefixes,
  earlier feasible slash split, multi-block PAX paths, normal/max-octal/overflow
  timestamps and nonzero timezones.
- `historical_tar_matches_real_git_empty_trees_and_block_padding`: actual empty
  roots, explicitly materialized empty subtrees, mixed trees and 0/511/512/1024
  byte payloads.
- `historical_tar_matches_strict_valid_raw_committer_whitespace`: raw commit
  objects, not normalized commit-tree identities; three whitespace variants
  must pass production-equivalent Git fsck before tar comparison.
- `historical_tar_exact_limit_and_signed_digest_are_enforced`: exact-cap success,
  cap-minus-one refusal and incorrect signed-digest refusal.
- `historical_tar_charges_before_disclosing_any_overlimit_chunk`: no sink callback
  before an over-limit header is refused.

Retained failures: initial empty-subtree/prefix155 mismatch; then earlier feasible
slash split mismatch; initial strict Clippy errors. Each was corrected before the
fixed-source full run. Review `sa-0-a78aa8f4` REQUEST_CHANGES found valid raw
committer whitespace; correction1db204e adds actual strict-fsck/Git-tar fixtures.
New separate-session exact-source `sa-0-ddf86256` APPROVE, with independent light
Git probes; not independent Rust execution or whole-card approval.

Final fixed-source serial gates all exit0:

| Gate | Actual result |
|---|---|
| Full proto package | **165 PASS / 0 FAIL / 1 ignored**, 35 summaries; includes tar5 and all bundle-validator19, no silent filters |
| Full runtime libraries | **173 default / 206 native PASS**, no fail/ignore/filter; includes all4 actual original-bundle mixed-history recovery cases in EACH mode |
| Native `manage_tail_daemon` | **2 PASS**, no fail/ignore/filter; actual daemon death/current patch/tail/changed-Wasm regression, not a new historical daemon qualification |
| Strict affected all-target Clippy default/native | PASS |
| fmt/diff/source immutability | PASS |
| Original forbidden grep | exit1 / zero bytes |
| Broader Git-helper census | NONEMPTY, retained; never equated with forbidden-name grep |

Raw logs, terminal-exit basis, source/host, log mtimes/collection time, hashes and
failed-before-fix logs are in
[`adr0031-d5c2a-tar/status.json`](adr0031-d5c2a-tar/status.json).
Execution start timestamps were not independently captured; no invented times.
No Cargo manifests/dependencies/lockfiles changed in these slices.

## One next gate: D5c2b strict-object integrity replacement

Do not redo FS projection or tar serialization. Replace remaining Git fsck only
after equivalently qualifying commit identities/header structure and strict tree
ordering/duplicates/object-format negatives. Existing bounded pack/tree parsing
alone is NOT equivalent. Retain original signed root/intermediate lookup,
authentication, immutable bundles, history-change race fence and current patch
successors. Keep killable helper CPU/memory/wall and lease/cancellation custody.
Only then remove loose repositories, Git executor/wrapper/dependency edges and
rerun real artifact/recovery plus current patch regressions and actual lock
closures. Never relocate executable Git into archive or drop checks to pass a
census. `BundleSink` is still used by current patch receive; retain that custody.

C2 interpretation52783, old UNKNOWN/current hosted failures and original E full
workspace/default+native PACKAGE/real paired architectures/required exact-head
CI/whole-card review/merge queue/main ancestry remain OPEN. No new owner card,
worktree, budget reset, acceptance waiver, merge or deployment.
