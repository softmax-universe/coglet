# Pending required-capability grant acceptance

This directory holds an executable reproducer for the ORIGINAL
`start-missing-capability` obligation, not another implemented supplemental case.
It is deliberately outside `conformance/hub2` and the implemented coverage count.
The full integration gate remains INCOMPLETE while this obligation is pending.
Do not change the expected `permission_denied` to match an observed product error.

From the repository root:

    cargo build --locked -p coglet-mock --features test-controls,native-engine --example router2_peer
    bash sdk/guest-rust/build-guests.sh
    conformance/run --registry crates/coglet-mock/router2-pending-grant.toml --cases crates/coglet-mock/pending-router2 --junit target/router2-pending-grant.xml

The same language-neutral fixture drives the actual reference and MockHub
listeners. It first starts, pauses and steps the real qualified counter and checks
its exact count/log bytes. That capable phase is retired and its ORIGINAL WAL
checked with the existing complete independent Python expectation/Rust reader.
A separate receiver stages the same signed code and installs while fully capable.
It retires the stopped handler, preserves the full catalog, signed manifest/code,
lifecycle method grants, delegation, target and authority database, and withdraws
ONLY the required operation grant from its current local configuration.

The first denied `hub.start` must return the exact non-disclosing nonretryable
`permission_denied`. Before forwarding the actual response to the harness, the
observer independently verifies the ORIGINAL WAL bytes/strict chain and EVERY
original Authority SQL table/schema against the capable install-only baseline.
If that assertion succeeds, subsequent fixture steps check stopped state, no guest
count, no start receipt and an identical original-ID retry. A failure at the first
error comparison does NOT claim the later wire steps were executed. No reply is
synthesized or normalized by this adapter.

The older active `native-start-missing-capability` fixture remains unchanged. It
withdraws catalog availability while retaining the operation grant and documents
an `unavailable` refusal; it is NOT the required-grant acceptance case.

Regenerate both fixtures with:

    python3 crates/coglet-runtime/tools/generate_router2_caps_cases.py

The pending reproducer must move into the normal shared suite and original
coverage mapping only after genuine wire/oracle success on both backends and an
independent review. A passing Rust helper test is not this acceptance.

## Owning runtime seam

The normative common error table classifies absent capability grants as
`permission_denied` (`spec/conventions.md`), and `hub.start` must check capability
grants (`spec/hub-protocol.md`). Current production recovery validates the signed
manifest via `DeviceHandler::verify_patch_code`; its manifest admission error is
flattened to `PatchError::Invalid("manifest_policy")`, then code-history recovery
exports its reason rather than its class. The outer device error mapper falls
back to `unavailable`. Preserve a typed policy denial through that path; do NOT
turn every malformed manifest/artifact or unavailable dependency into an
authorization refusal. The conformance adapter must not repair that product path.

This proof is trusted-local raw router transport, not Kernel sender-policy,
protected hosted build provisioning, daemon crash atomicity or native worker
latency qualification.