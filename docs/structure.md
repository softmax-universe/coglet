# Crate layering and in-process control envelopes

`python3 scripts/check_structure.py` enforces architectural boundaries over every
Cargo manifest in this repository, including nested workspaces and standalone
coglets. Use `--print-dag` to inspect dependency kinds and resolved package names
(the Cargo dependency alias is not the identity). Python 3.11+ is required; the
docs CI runner is Ubuntu 24.04, whose system Python satisfies this requirement.

## Dependency boundaries

| Source | Forbidden internal destinations |
|---|---|
| `sdk/guest-rust`, `sdk/fast-loop`, `sdk/memory`, `sdk/skills`, `sdk/coglet-kinds` | `coglet-hub`, `coglet-llm` |
| `coglet-engine*` | `coglet-hub`, `coglet-llm` |
| `coglet-hub::gate` | `coglet-hub`, `coglet-llm` |
| `coglet-types` | Every internal crate |
| `coglet-actors` | Every internal crate |

Every direct dependency is checked, including target-specific, optional, build,
and dev dependencies. Production/build transitive reachability is also checked,
so a helper cannot launder an illegal production dependency. Production/build
cycles fail. Dev edges are **not traversed transitively**: existing guest native
qualification depends on `coglet-mock`, which depends on router/LLM code, and
native dev graphs intentionally contain cycles. That existing test-only reach is
visible in `--print-dag`, not hidden by deleting dev dependencies. Promoting that
harness to a production dependency would fail. Missing future slice crates impose
no placeholder requirements; their rules take effect when their manifests exist.

## Authority and consumer mapping

All public types below live in `coglet_types::sealed`, separately from generated
wire schemas. They are not new protocol messages or an ABI extension.

| Envelope | Authority/token | Intended consumer |
|---|---|---|
| `AcceptedPolicyPatch` | `coglet-hub::gate` / `GateSealer` | fast-loop / policy installer |
| `GateAttestation` | `coglet-hub::gate` / `GateSealer` | router promotion path |
| `RollbackRequest` | Types contract tests only / `OptimizerSealer` | fast-loop / policy installer |
| `SetAsideStatements` | Types contract tests only / `OptimizerSealer` | fast-loop abstention state |

The retired optimizer envelopes have no live sealing owner; `OptimizerSealer`
remains reserved to Types contract tests, not a replacement authority. Gate grants
acceptance only after admission; a failed prediction does not forge a rollback.
Read-only opening is intentionally non-exclusive; it does not mutate runtime
state. Installing, freshness/replay checks, target/version checks, and matching
patch bytes to the attested candidate remain consumer/authority responsibilities.

Exact constructors and accessors:

```rust,ignore
GateSealer::acquire() -> GateSealer
OptimizerSealer::acquire() -> OptimizerSealer // Types contract tests only
AcceptedPolicyPatch::seal(&GateSealer, AcceptedPolicyPatchBody) -> Result<AcceptedPolicyPatch, SealError>
GateAttestation::seal(&GateSealer, GateAttestationBody) -> Result<GateAttestation, SealError>
RollbackRequest::seal(&OptimizerSealer, RollbackRequestBody) -> Result<RollbackRequest, SealError>
SetAsideStatements::seal(&OptimizerSealer, SetAsideStatementsBody) -> Result<SetAsideStatements, SealError>
// For each envelope E with its corresponding body B:
E::body(&self) -> &B
E::canonical_bytes(&self) -> Result<Vec<u8>, SealError>
E::open(&self) -> Result<&B, SealError>
```

Bodies have public fields and derive serde, Clone, Debug, PartialEq, Eq. Bodies
are plain proposals/inspection data, **not** installation permissions:

- `AcceptedPolicyPatchBody { coglet_id: String, policy_version: u64,
  patch: Vec<u8>, attestation_digest: [u8; 32] }`
- `GateAttestationBody { coglet_id: String, policy_version: u64,
  candidate_digest: [u8; 32], prediction_digest: [u8; 32],
  rehearsal_digest: [u8; 32] }`
- `RollbackRequestBody { coglet_id: String, policy_version: u64, reason: String }`
  (`policy_version` is the installed version to undo).
- `SetAsideStatementsBody { coglet_id: String, policy_version: u64,
  sequence: u64, rule_ids: Vec<String>, reason: String }`

IDs are nonblank and at most 256 bytes; reasons are nonblank and at most 4096
bytes. Patches contain 1..=1 MiB bytes. Set-aside names 1..=4 unique nonblank rule
IDs. An empty set-aside is rejected rather than implicitly clearing abstention;
a future explicit clear operation must define its own authorization semantics.

## Serialization and trust

Envelopes have private immutable bodies and a private in-process trust marker.
Content-binding choice: `canonical_bytes()` returns deterministic complete bytes
for **caller-owned hashing**, without adding a crypto dependency to coglet-types
or changing any downstream Cargo.lock. The bytes are a `coglet-control-envelope-v1`
NUL-terminated prefix, big-endian u64 type-name length, UTF-8 type name, big-endian
u64 body-JSON length, and deterministic float-free struct JSON. Every body field
participates, independent of JSON/CBOR persistence transport or trust state. The
authority/consumer computes SHA-256 outside this crate when it needs a digest.
`AcceptedPolicyPatchBody.attestation_digest` is the authority-computed SHA-256 of
`GateAttestation::canonical_bytes()`. No envelope digest is computed, stored, or
verified inside this module; evidence/link digests are opaque `[u8; 32]` fields
whose length/shape is enforced, not their semantic correctness. This API is
neither a MAC nor a signature and makes no serialized-integrity claim.

Both JSON and CBOR serde deserialization revalidate body invariants, reject
unknown fields/malformed fixed-size digest fields, and always create an
**untrusted** envelope. `open()` returns `SealError::Untrusted` even for a perfect
roundtrip. No serialized trust flag is accepted. The authority must semantically
re-admit stored/untrusted data and freshly seal it before execution. Do not
blindly reseal an artifact: canonical bytes and caller-computed hashes prove
neither origin nor approval. Bounds validate semantic content, not streaming
allocation budgets; callers must cap input bytes before general-purpose serde
decoding.

Rust cannot give a public constructor exclusively to another crate. The guard
therefore reserves token identifiers and explicit envelope sealing references to
the authority's canonical package **and path**; definitions/tests in
`crates/coglet-types` are exempt. Authorities must not export capability tokens or
sealing wrappers. This conservative source lint also scans comments/string
literals and is not a complete Rust resolver, macro expander, or hostile-code
sandbox. It complements private fields, non-deserializable tokens, untrusted
persistence, normal review, and runtime grants; it does not replace them.