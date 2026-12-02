# Router 2.0 conformance integration (incomplete)

Target: current `spec/hub-protocol.md` router **2.0**, per the explicit disposition
on card `t_01a2084063ee0c84`. Presence 2.1 is separate. This does not restore 1.0
negotiation or any removed Git control method.

Run from the repository root:

    python3 crates/coglet-mock/run_router2_conformance.py

The runner builds the test-controls example, invokes the shared language-neutral
`conformance/run` harness with `router2-conformance.toml`, and checks every exact
backend/case identity. Failure, error, duplicate, missing case or skip is an error.
Even if the implemented subset passes, it exits **2 (INCOMPLETE)** while the
coverage manifest lists any unfinished acceptance. It must not be wired as a
passing full-conformance CI gate in this state.

`conformance/hub2/` is the versioned port. The historical `conformance/hub/` corpus
is unchanged and is not router 2.0 evidence. The first 18 cases port enrollment,
health, event admission and the pre-enrollment session fence; their deadlines,
negative expectations and payloads are preserved except the explicit version
and canonical runtime-wake name changes. The pre-enrollment start test proves
the Session gate, not runtime start policy.

Both registry entries run the exact same cases and fixture provisioning against:

- A local reference listener wrapping the production `Kernel`/`Session` APIs.
- `coglet_mock::hub::MockHub`, including its actual listener/session lifecycle.

MockHub intentionally shares Kernel policy. This is backend wiring parity, not
an independently reimplemented router policy. No fake method is installed on the
ALPN. The pipe bridge forwards unmodified frames into authenticated loopback
QUIC sessions. Test-only fixed invites use the producer's feature-gated local
provisioning API, not wire rewriting or direct fixture database provisioning.

Before the final reply, independent read-only SQLite connections check exact
allowlisted peers, hashed invite consumption and exact initial method grants.
The event cases additionally check all persisted event targets/payloads and
ordered admission audit records, cursors, retained batch bytes and source
watermarks against independently selected admitted request indices, not observed
replies. Observer controls commit deliberately corrupt state variants and require
refusal; no observer performs migrations or repairs. Mock listener panics and
teardown failures propagate through `shutdown_checked`.
The harness requires the peer's clean exit so a late oracle failure cannot pass.

`router2-coverage.json` retains all 60 original case identities plus additional
normative acceptance groups. Pending entries are unfinished, not retired or
skipped-away coverage. Removed Git publication/fetch scenarios need meaningful
signed-patch or log-stream replacement proofs; copying their names into a passing
report would not qualify them. Native runtime/manage, all-method relay, scoped
receipt recovery, saturation/crash and build/replay coverage are still required.

Local observer/gate controls:

    cargo test --locked -p coglet-mock --features test-controls --example router2_conformance_peer
    python3 -m unittest discover -s crates/coglet-mock/tests -p 'test_router2*.py'

No full acceptance, final exact-head approval, CI qualification or merge is
implied by this staged implementation.
