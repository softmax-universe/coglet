# Required Rust source and transform publication provenance

The required `rust` check runs on the PR head or merge-group SHA. It checks
workspace metadata and formatting and runs the wire type and filesystem tests.
Run affected crates locally as described in [AGENTS.md](../AGENTS.md).

Dispatch `rust-deep.yml` for the revision that needs full qualification;
`full-ci` no longer starts it from a PR label. The daily `rust-deep-daily` schedule
also calls it on `main`; that run is not a required check and files no card when
it fails. It selects the immutable event PR head for pull requests and the event
SHA for dispatch, schedule and reusable workflow runs.
For browser qualification, dispatch `docs-browser.yml` on the branch revision; no
label starts it. For full pre-merge Mac qualification, add `mac-ci` or `full-ci`
to a non-draft PR (again after each push) or dispatch `softmax-mac-deep.yml` on
the branch revision. Record each run URL and qualified SHA in the PR.
Softmax Mac deep qualifies changed `main` every two hours instead of each push.
A red main is detected up to two hours later, plus Actions scheduling/queue/run
time. Finish the active scheduled run and keep only the latest pending one;
inspect the full interval since the last fully verified scheduled or main-dispatch
ancestor. Partial/docs runs may skip only their own exact commit, never seed
another interval. Failed, cancelled or uncertain evidence forces native work.
All five native jobs remain available, with independent interval path selection.
A labelled PR run still selects from the PR's own diff. Repeat dispatches skip
Mac execution only with successful same-checkout-SHA UI, xcframework and universal
attestation plus every required job/step. Reused runs cannot mint evidence.
Release cuts still require a fully qualified commit; choose one already qualified
or dispatch that exact commit rather than assuming newest main is qualified.
Required PR/queue contexts and the main-health hold are unchanged; main-health
consumers must track scheduled deep failures as well as required contexts, not
expect a native result on every main commit. No merge-group starts deep work.

Every native producer and aggregate checks out that same SHA. Required inputs
fail closed except for the explicitly versioned recall addition: a PR head that
is not descended from executable recall commit
`c456d60b4267cc7613594367005c1c862ff745ed` and has no recall tree may defer
recall-only qualification. This is not a checkout fallback or recall proof.
Any recall tree (including a partial import) or descendant head must contain all
recall qualification inputs as regular Git blobs. Deletion, shallow/missing
ancestry objects and invalid events fail. Dispatches require recall. For an older PR,
qualify the integrated recall guest separately before release.
`scripts/ci/recall_qualification.py` owns this bounded compatibility rule.

Both native architectures, their paired aggregate, selected-profile peer,
standalone and hosted memory, private foundation and retained-LKG restore checks
are mandatory for full Rust qualification. Private foundation remains default-off
foundation regression coverage, not H-private qualification. Draft PR and proven
unrelated-path skips retain the required aggregate's fail-closed DAG checks.

The source job retains full Git history for three-dot event-base/head path
classification, exact-tree reuse lookup and the recall introduction boundary.
`scripts/ci/ci_inputs.py` owns shared path policies and deterministic Git-tree
hashing. The CLI adapters retain suite-specific qualification and attestation
schemas; only successful, non-skipped exact-input runs can be reused by the
merge queue. Missing Git objects or API errors force execution, never reuse.

Manifests continue recording `git rev-parse HEAD` as `actual_checkout`; native
pairing, artifact digests and the authenticated publication verifier remain
authoritative. A green required check alone does not authorize publication.
Merge-group runs qualify their actual merged source, not a PR head substituted
from another checkout.
