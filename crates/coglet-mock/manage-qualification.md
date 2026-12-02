# Manage mock qualification

`manage::MockPatchReceiver` is an independent filesystem-only device handler.
It uses current Session framing over encrypted iroh and shared Authority/PatchStore
SQL custody. `MockHub` remains the reference Kernel's router wrapper, not a device.
Use an Authority dedicated to this mock, never another runtime's Authority.

## Finite stopped-device profile

The receiver implements verified preinstall staging, actual `hub.install` of the
exact staged signed patch, stopped `hub.status`, installed delta-patch CAS and
original-scope `hub.receipt`. It has its **own** FULL-synchronous SQLite
`mock-installed.sqlite` in its private quarantine directory, bound to the exact
router/device IDs. Installed files, generation and terminal receipts commit in
one transaction; Authority's writer precedes this store's writer. Installed
patches use `PatchStore::reconcile_installed`: an interrupted SQL terminal mirror
reads the original state receipt before current authority/CAS and never repeats
the code cut. Preinstall absence is checked again under the same Authority writer
that serializes install. Patch IDs and install IDs cannot cross methods.

This profile never runs a guest: the stopped, idle boundary is its only apply
boundary, step zero. There is no scheduler, native engine, mutable private-data
API, log producer or tail implementation yet. Other methods fail unavailable.
The finite executable policy accepts capability-free ABI1.0 manifests with exact
target identity, structural Wasm/provenance validation and actual engine-independent
ABI admission. This is NOT authenticated H-build qualification or instantiation.
State receipts have an explicit4096-row capacity and fail before new effects;
there is no receipt eviction. Existing code/custody cap validation is retained.

## Named execution

`cargo test --locked -j2 -p coglet-mock --test manage_preinstall` includes:

- `mock_preinstall_wire_retains_original_receipt_scope_and_reopen`: signed
  multichunk root patch, exact staged files/generation, original retry, receipt
  poll, foreign/unknown nondisclosure with both method grants, originalSQL reopen.
- `mock_preinstall_wire_rejects_replay_base_paths_signature_and_oversize`:
  immutable failed replay/base/traversal/revision receipts; forged signature has
  no receipt; higher-generation replacement. Its size test is client admission,
  NOT receiver raw-size proof (the neutral suite below covers raw refusal).
- `mock_preinstall_wire_enforces_actual_abi_manifest_and_provenance`: missing
  executable, no-ABI module, invalid provenance/identity/capability, actual revoke.
- `mock_preinstall_reopen_completes_original_queued_id_without_retransmission`:
  explicit local SQL queued seam, then original-ID completion/reopen, not SIGKILL.
- `installed::mock_installed_state_first_receipt_recovers_failed_sql_mirror_after_revocation`:
  actual encrypted installed patch commits state, injected SQL mirror failure
  leaves original queuedSQL, actual peer revocation, retirement/originalSQL+state
  reopen mirrors the same applied receipt, one audit row and exactly one code cut.
  No native execution/process death/autonomous in-process retry claim.
- `installed::mock_install_receipt_scope_and_cross_method_ids_are_fenced`:
  foreign receipt scope (both permissions provisioned), foreign identical install,
  original install retry, patch/install ID collisions in both directions and
  revoked original-method receipt authority.

The **same language-neutral wire corpus** runs against this receiver and actual
DeviceHandler: see `../coglet-runtime/manage-preinstall-conformance.md`.
`--installed` executes39 named checks EACH, zero skips (preinstall18 + installed21),
including actual root consumption, live tree/generation, installed base/replay/
path/revision/executable/forgery/rawoversize, delta CAS, immutable original
preinstall/installed/install receipts and original-store reopen/watermark.
This is stopped-device interoperability, not native/guest/log/daemon qualification.

## Failures and boundaries

The new boundary corpus found an actual shared Authority issue: lifecycle
collision checks unconditionally queried the retired Git ledger, so a clean
filesystem-only mock install failed unavailable. The boundary now checks each
present ledger inside the same transaction and preserves query/schema failures
as fail-closed. The named proto unit test covers absent/present ledgers, both
collisions and malformed-table refusal. No Git ledger is created for this mock.

An initial harness assertion incorrectly called a new-ID identical same-owner
install a conflict. The retained runtime contract returns the original receipt
for that identity; the harness now explicitly checks that behavior. The mock
matches it without inventing a new operation receipt. Neither this correction
nor the missing-ledger failure is a required-CI rerun/stability claim.

Remaining phase A: log production/tail and the same reference/mock cursor corpus.
Broader alias/cutoff, concurrent/process-death/native recovery, full workspace/CI,
independent whole-card review and landing remain unqualified. Frozen conformance
inputs are unchanged. PR235 stays DRAFT / DO NOT MERGE OR DEPLOY.
