# Retained pre-manage custody (not a wire implementation)

ADR-0031 removes the Git control plane, not original durable evidence. This
bounded archive owns the **literal original identities** used to interpret
pre-manage records. It does not accept requests, provision grants, transform
history, execute Git, export code, or complete historical queued work.

`crates/coglet-proto/src/retired_method.rs` is a closed enum of `hub.git.push`, `hub.git.fetch`, and
`hub.git.refs`, the removed method family from ADR-0031. Its parser recognizes
only exact originals, never `manage.patch` or another current method; `as_str`
returns the original bytes, not an alias. Runtime recovery and the proto retained
reader use this same representation from `coglet-proto`. Current request and
provisioning validation still uses current generated types and rejects these
identities. Negative wire/grant/delegation tests use these actual archive
specimens without changing the receiver path or assertions.

## Immutable inputs

`local-producer/policy_local_replies{,.schema}.json` are exact, unmodified files
from `b34398f7d8a14fd2126ab64c438c89b1df15c8a3` at
`crates/coglet-runtime/tests/vectors/`. They contain original historical producer
reply specimens alongside current patch cases and their closed disjoint schema.
Their hashes are fixed by `retained_archive::archived_producer_vectors_and_schema_keep_the_original_bytes`:

- vectors: `0e3da00ac0a43ce7ce2e4b24f756e3faaa39ce0d520a67641e1f2febb6804973`
- schema: `502056fca1773cc345c9b9323e68c8d239c8803d1b9839bae01c0faeadec033c`

Both runtime library reply-vector tests and actual producer-daemon reply
validators still consume these exact files. Archive location does not mean
unexecuted tests. New protocol changes must not rewrite the original specimens;
add separately versioned inputs instead. The independent signed specimen remains
`tests/fixtures/history/pre-manage-signatures.json`; its original method is
checked against this typed representation by the required retained-archive test.
Frozen conformance inputs remain in `conformance/` unchanged.

## No authority migration

The original-method SQL grant parameter comes from `RetiredMethod::CodePush`,
not the current management catalog. Receipt disclosure still holds one Authority
writer/BEGIN IMMEDIATE snapshot and checks exact peer, original actor/ticket,
target, original grant and scope generations, ended-ticket status, audit mode,
trusted time after acquisition and fresh time before disclosure. Current
`hub.receipt` authority is separately required by the receiver. Losing original
authority hides known and unknown IDs identically even if `manage.patch` remains
authorized. Scope, request, signed bytes, digest, receipt and audit are not
rewritten. Recovery retains original unknown/detached/queued fences.

Required executed guards: proto `authority::accepted_refs::retention_tests`,
current wire `device_lifecycle::retired_receipt`, runtime `retained_archive`,
`policy_local::reply_tests`, original managed/code/hash-upgrade recovery tests,
current grant/delegation/stream rejection suites and native producer-daemon reply
qualification. A grep result alone is not custody or security proof.
