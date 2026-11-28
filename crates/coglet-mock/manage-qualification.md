# Manage preinstall mock qualification

`manage::MockPatchReceiver` is an independent filesystem-only preinstall device
handler. It uses current Session manage streaming over encrypted iroh and the
shared Authority/PatchStore SQL writer. `MockHub` remains the reference Kernel's
router wrapper; it is not itself a device receiver.

The receiver has no install method, installed WAL, live status, guest execution
or log producer. Use an Authority dedicated to this mock, never an installed
runtime's Authority. Other methods (including tail) fail closed as unavailable.
The finite policy accepts capability-free ABI 1.0 manifests with exact target
identity, shared structural Wasm/provenance validation and actual engine-independent
ABI admission. This is NOT authenticated H-build qualification or instantiation.

## Executed receiver tests

`cargo test --locked -j2 -p coglet-mock --test manage_preinstall`:

- `mock_preinstall_wire_retains_original_receipt_scope_and_reopen`: signed
  multichunk root patch, original operation retry, exact staged files/generation,
  real wire receipt poll, foreign/unknown nondisclosure with BOTH receipt and
  original-method grants, handler retirement/original SQL reopen and retry/poll.
- `mock_preinstall_wire_rejects_replay_base_paths_signature_and_oversize`:
  immutable failed receipts for new-ID replay, forbidden preinstall base,
  traversal and false revision; forged signature has no receipt; declared
  oversize refuses; failed candidates preserve the watermark, and higher
  generation initial staging can replace it. Oversize is a client admission
  refusal, NOT receiver raw-oversize qualification.
- `mock_preinstall_wire_enforces_actual_abi_manifest_and_provenance`: missing
  executable, structurally valid empty Wasm with matching provenance (no ABI),
  bad provenance, wrong manifest identity and ungranted capabilities refuse
  without staging/watermark advancement; valid generation 1 then succeeds;
  actual peer revocation denies the next wire patch.
- `mock_preinstall_reopen_completes_original_queued_id_without_retransmission`:
  real SQL queued admission at an explicit local test seam, then receiver reopen
  completes that original ID, observed through real receipt polling; second
  reopen retains it. This is NOT wire queued admission, process death or SIGKILL.

`mock-manage-package1-7d88c0d.log` in the task workspace records the full package:
42 PASS, zero failures/ignored; the four tests above are included. Strict
all-target mock Clippy, full workspace all-target check and eight full locked/
offline metadata closures passed. No native suite/full workspace test/hosted CI
or full router-conformance claim follows from those checks.

## Failures and boundaries

The initial compile-red proved the receiver module absent. Integration compile
failures and request/schema/transfer-root failures were fixed in the new mock.
Direct `encode_typed` on arbitrary-precision JSON numbers did not preserve the
wire numeric profile: validation now uses the existing wire encoder and strict
current-schema decoder. The transfer quarantine is created before receiving.
A parallel-test peer-limit failure was caused by different fixtures sharing the
same fixed authenticated device identity; each isolated fixture now has its own
random device key, without changing production scheduler limits or timeouts.
Final package runs use ordinary parallel tests. These are not flaky required-CI
rerun claims; no required check was cleared here.

This Rust target is **not the language-neutral common reference/mock suite**.
The common signed patch conflict/replay/path/oversize corpus, mock installed
activation and log producer/tail, reference/mock shared harness, alias cutoff,
raw oversize/per-chunk revocation and broader recovery remain unqualified. Frozen
conformance inputs were not rewritten. PR235 remains DRAFT / DO NOT MERGE/DEPLOY.
