# Router 2.0 refusal subset (full group remains pending)

The shared router2 registry runs nine supplemental refusal cases against both
reference Kernel and MockHub. Reproduce inputs with
`python3 crates/coglet-mock/generate_router2_refusal_cases.py`; run them together
with the other current 2.0 cases using `run_router2_conformance.py`.

The raw peer does not call Session request validators or synthesize replies.
Each refusal must leave every user table in an independently reopened read-only
SQLite transaction unchanged. Cell types and exact bytes are retained. Explicit
positive controls are checked independently for exact peer, consumed invite hash,
grants and health metadata; they may not alter unrelated tables. This is a logical
SQLite observer, not a daemon crash test or byte-identical SQLite-file proof.

Three version cases prove obsolete-only 0.1/1.0 offers do not consume invitations,
no operation is admitted before negotiation, mixed 1.0+2.0 selects exactly 2.0,
and obsolete re-enrollment cannot downgrade an existing 2.0 connection. These
require canonical full failure objects and terminal EOF, not just matching a code.

Six removed-Git transport regressions send historical push/fetch requests (and
an explicitly constructed unknown `hub.git.refs` request) before and after
negotiation. They observe actual schema rejection: exact QUIC reset1, zero bytes,
no durable effect, followed by a real 2.0 positive control on the same link.
They DO NOT qualify the normative typed unknown-method `invalid_argument` rule
(spec/hub-protocol.md method table), nor resolve its interaction with the
malformed-schema stream-reset rule. No production or spec behavior was changed
here to make these observations pass. Their success is supplemental, not a
replacement for any original acceptance case.

`removed-method-and-version-refusal` stays in `additional_pending`. Still needed:
full typed unknown-method policy, real runtime-direction refusal/control, and
dated debug-alias cutoff/missing-clock proof on both backends. Current debug.*
names are temporary dated aliases, not unconditionally removed methods. The
backend listeners currently use system-clock Sessions; the raw fixture must not
pretend changing a JSON field or requester clock changes the responder clock.

Neither this tranche nor a passing implemented subset closes whole-card
acceptance; the runner continues to return INCOMPLETE while any group is pending.
