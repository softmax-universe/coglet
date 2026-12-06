# Exact-origin Work gateway composition

The trusted hub startup member `work_gateway` is an optional second gateway
worker. It uses the same closed settings shape and execution path as `gateway`.
It does not replace the original gateway, its origin, its grants, or its ledger.
Absence keeps the historical startup behavior.

## Required invariant

The additive worker is bound to the configured Executor Work adapter by exact
`work_adapter.coglet == work_gateway.origin.coglet`. Matching a runtime device,
endpoint, route, trace, or top-level alias is not this comparison. The original
and Work gateway cannot share an origin coglet or dedicated sender actor.
Validation runs before Work grant epochs are burned or listeners are exposed.

Each worker retains its own immutable host policy and original-ID uncertainty
ledger. A configured worker's failure ends the whole gateway host. Shutdown
signals all workers and drains every blocking owner, including after a sibling
panic, before releasing the hub StateLock. A failed worker is not automatically
restarted or retried.

The worker still requires the actual enrolled runtime Session and live readiness
origin, immutable code/manifest/tree/trace pins, authenticated journal acquisition,
current RuntimeAuthority and the normal budget/provider/receiver gates. The
startup equality check supplies none of those authorities.

## Suggested mechanism

Keep `gateway` and its existing `llm-gateway.db` unchanged. Provision a separate
`work_gateway` only after the Work runtime has been qualified under its own
exact-origin readiness and current grants. The additive ledger name is
`llm-work-gateway-<complete coglet identity suffix>.db`, inside the existing
protected hub root. The suffix is validated as a complete coglet ID, never a
caller-selected path or an abbreviated identifier. Retained settings cannot be
changed in place to reuse either ledger under another origin or actor.
The original gateway must remain configured and its retained ledger must already
exist. The additive worker independently reads that policy before creating its
ledger; omitting the original config cannot turn original uncertain IDs into
fresh work in a second ledger. Missing or malformed original custody refuses
without creating or repairing it. Bootstrap a new standalone original gateway
before enabling this additive option; it is not a same-startup bootstrap path.
Before creating the Kernel, binding listeners or starting either worker, startup
compares the complete configured original policy with its retained bytes. This
read-only preflight prevents the additive worker racing a legacy worker's later
policy refusal. It also checks any existing additive ledger read-only against the
complete Work policy and rejects the router identity as its sender before adapter
admission. An absent additive ledger is not created by preflight; malformed or
changed retained custody is refused without repair. Worker-side checks remain in
place; preflight is no authority lease.

No new provider credentials are installed by this option. It reuses the existing
SecretStore resolution and supported pool transport; it does not authorize a paid
fallback or transfer a broker-vended key to another service.

## Not qualified by this option

This is additive gateway plumbing, not a complete memory/reasoning consumer or a
live activation recipe. In particular:

- The Work adapter's intent grants do not grant model or memory access.
- Matching configured identities does not establish a signed registered consumer.
- A seeded guest-local Index is not actor-authorized Session memory. Private seed
  state cannot be relabeled public or exported through generic journal reads.
- A trusted-local memory or fast-loop socket is not a remote Work consumer. Do not
  repoint the Work adapter at those sockets or borrow their administrator Witness.
- Distinct Session targets require explicitly reviewed child-operation binding
  and independent grants. Do not substitute one target's Witness or rewrite a
  remember/recall request into ask to pass current WorkEntry matching.
- Private ingress, final materialization, provider disclosure, per-Pending-wake
  publication, cancellation, receiver custody, and original-ID reconciliation
  remain independently required. Existing default-off guards are unchanged.
- Existing identities, WALs, history, refusal markers, immutable host policies,
  original operation IDs and uncertain custody must survive rollout. No reset,
  rekey, history deletion or retry of uncertain effects is permitted.

Tests in `gateway_worker::composition::tests` cover this startup/ledger/supervisor
subset only. They are not real compiled consumer, native provider, private
transport, hosted rollout, or ask/remember/recall end-to-end qualification.
