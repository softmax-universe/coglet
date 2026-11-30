# Rust CI artifact custody before reruns

Attempt-qualified artifact names prevent name collisions and keep consumers on
one current attempt within the same run. They do **not** guarantee GitHub retains
prior artifact bytes or URLs: a full rerun can remove previous artifacts,
regardless of their names. The synthetic namespace test in
`scripts/ci/test_rust_artifacts.py` proves naming and selector isolation, not
service retention or native execution.

## Required preparation

Before an authorized full rerun when prior evidence must be preserved:

1. Pin the source SHA, workflow run ID and completed attempt. Record the complete
   paginated artifact inventory, including names, IDs, digests and expiry state,
   and the full job inventory, conclusions, logs and source/run/attempt bindings.
2. Download **every** raw artifact ZIP and all run/job logs. Check ZIP digests
   against the inventory and ZIP CRCs. Verify manifest-listed member hashes,
   source/run/attempt/architecture identities and expected producer/consumer
   coverage with the production validators, including raw-state assertions.
   Metadata snapshots or selected artifact subsets are not preservation.
3. Bundle all raw bytes, inventories, manifests and logs with checksums for every
   file. Preserve them in the already-authorized private durable store; do not
   publish private evidence or export credentials. Retain the original copies.
4. Independently retrieve the stored bytes on a different host, reconstruct any
   split archive and verify every part, the whole archive, all inner file hashes,
   ZIP digests/CRCs and provenance. A successful upload, attachment metadata or
   same-host scratch copy is not off-host custody. Fail closed on any missing
   byte, incomplete inventory or identity mismatch before triggering the rerun.
5. Recheck current source/run/attempt and the owner's bounded rerun authority.
   If another actor already started the authorized attempt, observe it rather
   than starting another. This procedure itself grants no rerun or spend budget.

After the new attempt completes, retrieve and fully verify the prior archive
again. Archive and independently verify the new attempt by the same procedure,
then obtain independent review of the actual preserved pair and exact repair
head before normal green-CI/merge-queue landing. Do not delete or overwrite old
evidence. Report archive custody separately from original GitHub URL retention;
if original URLs fail, say so. Missing old bytes remain a failed observation,
not something a later successful pair retroactively recovers.

## Qualification boundaries

Payload validators must continue rejecting foreign run IDs, stale or mixed
attempts, wrong source SHAs, missing architectures, incomplete inventories and
raw-state mismatches. Failed-only reruns cannot reuse an earlier producer leg
as current-attempt qualification. Synthetic fixtures never substitute for the
real producer/consumer evidence.

If a later documentation-only correction changes the repair SHA, identify the
historical pair's actual SHA explicitly and review the diff to establish that
executable workflow behavior and validators are unchanged. Obtain fresh review
and required CI at the new head; never relabel historical evidence as execution
at that head. This procedure does not waive the [quarantine policy](ci-quarantine.md),
independent review, or any release owner's custody.
