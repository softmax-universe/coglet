# Required Rust source and transform publication provenance

The required `rust` workflow selects the immutable event PR head for pull
requests and the event SHA for push, merge-group and reusable workflow runs.
Every native producer and aggregate checks out that same SHA. There is no
historical ancestry fallback: old branches must provide the current qualification
inputs, and missing inputs fail rather than disabling checks.

Both native architectures, their paired aggregate, selected-profile peer,
standalone and hosted memory, private foundation and retained-LKG restore checks
are mandatory whenever Rust CI runs. Private foundation remains default-off
foundation regression coverage, not H-private qualification. Draft PR and proven
unrelated-path skips retain the required aggregate's fail-closed DAG checks.

The source job retains full Git history for three-dot event-base/head path
classification and exact-tree reuse lookup, not for dated boundary checks.
`scripts/ci/ci_inputs.py` owns shared path policies and deterministic Git-tree
hashing. The CLI adapters retain suite-specific qualification and attestation
schemas; only successful, non-skipped exact-input runs can be reused by the
merge queue. Missing Git objects or API errors force execution, never reuse.

Manifests continue recording `git rev-parse HEAD` as `actual_checkout`; native
pairing, artifact digests and the authenticated publication verifier remain
authoritative. A green required check alone does not authorize publication.
Merge-group runs qualify their actual merged source, not a PR head substituted
from another checkout.
