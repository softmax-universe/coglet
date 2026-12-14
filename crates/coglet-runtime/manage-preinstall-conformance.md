# Shared filesystem manage conformance (bounded)

This is a **bounded language-neutral black-box suite**, not full router/core
conformance. It runs the same JSON case corpus and procedural wire checks
against actual `DeviceHandler` and independent `MockPatchReceiver`, via encrypted
iroh. The test-only stdio bridge is
`examples/manage_preinstall_peer.rs`; no product method is installed for fixture
controls. Reference and mock share the production Authority/PatchStore and wire
code; they are distinct receivers, not independent custody implementations.

## Reproduce

From repository root, with Python 3.11+, OpenSSL with Ed25519 support, and a
private writable scratch directory:

```sh
cargo build --locked -j2 -p coglet-runtime --example manage_preinstall_peer
python3 crates/coglet-runtime/tools/manage-preinstall-conformance.py \
  --scratch "$HERMES_KANBAN_WORKSPACE" \
  --output "$HERMES_KANBAN_WORKSPACE/manage-common-results.json"
cargo test --test integration --locked -j2 -p coglet-proto  -- manage_session_boundaries::
```

Add `--installed` to the Python command to execute the same **39 named checks
per receiver / zero skips** (preinstall18 + installed21). This consumes the real
staged root through signed `hub.install`, checks stopped/live status, immutable
install retry and identity idempotence, cross-method ID conflict, installed
missing/stale base, replay, traversal/absolute path, revision/executable rejection,
forged signature and raw oversize, then a genuine one-file delta CAS. It verifies
original preinstall/installed/install receipts and live tree/watermark through
retirement and reopen of each peer's original stores. Inputs and delegation are
independently signed in Python/OpenSSL; the bridge exposes only public node IDs,
not an accepted proof or expected result. Installed mutations are in
`tools/manage-installed-cases.json`; procedures in `tools/manage_installed_cases.py`.

The independent mock now owns a stopped installed-state store; the reference
uses its actual private WAL. Neither shared route executes a guest. An initial
new-ID identical-install assertion was corrected to the retained same-owner
identity-idempotence contract; the test now requires the **original** receipt.
A clean mock install then exposed the unconditional retired-ledger SQL query in
Authority lifecycle ID fencing; the fix preserves every present-ledger collision
and malformed-schema refusal without initializing a retired Git table.

The Python driver imports only the existing neutral `conformance/wire.py`, not
implementation code, generated types or spec result oracles. It independently
assembles a minimal ABI Wasm, computes Git-SHA256 code-tree identity and signs
canonical Patch bytes with OpenSSL/test-only keys. The bridge provisions grants
and delegation independently of case expectations. It receives no case name,
expected error, expected receipt or pre-signed output. It forwards literal raw
frames and input FIN, exposing output frames and actual output EOF. It does not
use the Session client's patch/schema checks, so a client-side over-cap refusal
cannot count as receiver proof.

`tools/manage-preinstall-cases.json` supplies eight signed negative input
mutations. The same procedural sequence adds initial multichunk apply, exact-ID
retry, forged signature, raw over-cap declaration, higher-generation replacement,
original receipt after replacement, absence of receipts for pre-admission
refusals, original applied/failed receipts across handler+SQL reopen, and the
recovered generation watermark. Output contains **18 named checks per receiver,
zero skips**. The same original SQL file is reopened after handler retirement;
there is no process death, copied snapshot or fresh network connection. Every
terminal response is followed by actual FIN verification. A byte/frame/reset or
case mismatch exits nonzero. Temporary fixture keys are deleted by the harness.

## Receiver defect exposed and repaired

Before the transport fix, the raw `size=67108865` request reset the stream rather
than returning the specified `resource_exhausted`: bounded request schema
validation rejected it before the transfer receiver could issue its typed cap
refusal. Sender-side rejection had hidden this defect.

The responder now validates all other request fields using a size-only bounded
projection, retaining the original envelope. After connection eligibility,
direction and version checks, over-cap declarations receive the typed error
before handler entry, credit, quarantine allocation or durable admission. This
is not a new accepted request size. Client request validation is unchanged.
Malformed remaining fields continue to reset. The focused test
`raw_patch_oversize_is_typed_before_handler_and_other_bad_fields_still_reset`
checks cap+1 and uint64-max, malformed digest/target/extra field/timeout/size type,
no handler calls/no quarantine, exact-cap credit, and a subsequent valid upload.
No 64MiB buffer is allocated to prove the declaration boundary.

Initial development also sent an invalid extra field on hub-end and correctly
received a reset; the harness was corrected to the closed end schema. Neither
that reset nor the initial over-cap failure is erased by later passes.

## Explicit non-claims / remaining scope

- Default is preinstall only; `--installed` adds the stopped install/live-CAS
  subset above. Neither qualifies native engine/guest, H-build, mutable private
  state preservation, log production or tail.
- Original receipts are checked over the wire before and after original handler/
  SQL reopen, but this new shared suite does not kill a daemon. Existing separate
  recovery tests remain necessary and cannot be relabeled as shared-suite
  process-death proof.
- No tail/rotation/restart corpus, alias/cutoff corpus, cancellation/revocation,
  concurrent writer proof, actual 64MiB encoded-boundary upload or full frame
  adversarial inventory. Other focused tests cover some of these separately.
- No shared `conformance/` layout or frozen input changes. No full workspace,
  native-package, exact-head hosted CI, final whole-card review or landing claim.
- Source-tree/build metadata in these finite capability-free fixture manifests
  is test input, not qualified router build attestation.
