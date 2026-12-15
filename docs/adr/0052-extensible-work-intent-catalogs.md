# ADR-0052: Opt-in WorkRouter intent catalog registration

- Status: Accepted and shipped (opt-in catalog registration merged in `coglet-hub`); no implicit grants
- Related: [ADR-0051](0051-face-authorized-work-handoff.md), [extension profile](../../spec/extensions/intent-work.cddl)

## Decision and required invariants

Add a trusted-local Store configuration operation, not a hub RPC, guest import,
peer advertisement or automatic catalog upgrade. Built-in intent v1/v2 artifacts,
their pins, Face behavior and browser registration/readiness/join gates do not
change. Generic catalogs cannot claim the built-in ask/remember/recall/do kinds.
Product-specific catalogs and effects stay in their consumers' repositories.

`Store::work_catalog_register(link, registrar, consumer, raw, binding, now)`
selects exact bytes for ONE previously unused WorkLink. `WorkCatalogBinding`
contains `pin` (lowercase SHA-256 of raw bytes), namespaced `kinds`, and exact
opaque `body` / `target` scope (1–128 UTF-8 bytes each). Registration is immutable:
identical retries are allowed; rotation requires a new explicit WorkLink/runtime
identity. A link with historical work or browser registration cannot be upgraded.
The existing WorkLink revoke operation disables use, without deleting history.

Configuration authority is explicitly the existing target-scoped `manage.write`
grant, under the same enrolled hub/device/target and signed delegation as that
link's runtime. This ADR adds a trusted-local use of that configuration authority;
it does NOT extend the frozen `manage.write` wire request or expose registration
to a remote file writer. The registrar Witness and the registered runtime
consumer Witness are supplied separately. The consumer must equal the already
pinned WorkLink Witness and hold its OWN current `hub.inbox` grant and actor/ticket scope;
registrar authority never substitutes for consumption authority. The `manage.write`
configuration Witness cannot also serve as the consumer. Both exact pins
are retained and re-intersected with current Authority at execution, dispatch
(including actual transport polls), completion and report disclosure boundaries.
Shape validation grants no configuration, execution, provider disclosure or
private-memory authority. Private WorkLinks are refused.

Requests keep the original request/owner/executor/turn/call/epoch/deadline tuple
and add `catalog`, `kind`, `body`, `target`, `payload`. `catalog` must equal the
already selected binding digest at BOTH routers: caller JSON cannot select it.
`body` and `target` must equal the explicitly installed scope. The request digest
covers every field. Per-kind payload rules are part of the pinned catalog.
Unknown pins/kinds, mismatched scope, extra envelope fields, invalid tuple,
profile violations and request bytes over 8192 fail closed before admission.

Catalogs use the existing catalog JSON/IR format and five intent operations.
Version, namespace, schema URI mappings, entries, operations and every legacy rule except `intent-request`
are unchanged. The complete artifact must pass the same runtime catalog loader
before persistence. `intent-request` and additional payload rules may be supplied;
all references must exist, be acyclic and satisfy finite expansion bounds.
Raw bytes are limited to 64 KiB, rules to 256, expansion to depth 64 / 8192 nodes
per rule. The built-in common tuple is checked independently of supplied rules.
The fixed legacy report/cancel shapes cannot be weakened through references.
The example fixture is synthetic, not a production consumer or a grant.

Custody remains the ONE existing Store ledger: retained request bytes and
consumer provenance, exact authenticated transport/receipt scope, write-once
terminal, cancellation, expiry and durable dedup. Generic assignment requires an
explicit authenticated consumer and is disclosed at most ONCE. A lost assignment
is possibly entered: never assign again, even after reopen; expiry yields a
nonretryable unknown-effect terminal. A late conflicting completion cannot
replace that receipt. This deliberately favors fail-closed uncertainty over
reliable re-execution; consumers must retain original-ID actuator custody too.
Cancellation fences a terminal not yet published and masks any queued success.
No catalog makes work survive a turn/epoch change: the origin must send its
ordinary cancel on next turn/barge/revoke; runtime lifecycle/provider integration
is the consumer's responsibility, not permission inferred from schemas.

## Suggested mechanism and integration

Use the existing Immediate writer and Authority transaction, permanent immutable
WITHOUT ROWID configuration rows, exact-row-count checks and audit-before-commit.
No second effect queue or mutable global catalog resolver is required.
The installed Work adapter derives the sole active runtime link and advertises
its selected catalog; default links still advertise the historical v1 catalog.
Several simultaneously matching links fail closed rather than choosing a body.
Use a separately scoped consumer identity/link for each independent body/target.
The runtime must separately install the SAME reviewed bytes through its existing
trusted-extension catalog loader and independently grant intent operations.
No socket capabilities message installs a trusted runtime catalog or grant.

Example trusted-local provisioning (the Witnesses come from real Authority,
not deserialized guest JSON):

```rust,ignore
let binding = WorkCatalogBinding {
    pin: reviewed_sha256.to_owned(),
    kinds: vec!["example.move".to_owned()],
    body: "example-body-1".to_owned(),
    target: "example-target-1".to_owned(),
};
store.work_catalog_register(&link, &registrar, &consumer,
    reviewed_catalog_bytes, &binding, &trusted_clock)?;
// Request: original tuple plus catalog=binding.pin, kind="example.move",
// body=binding.body, target=binding.target, payload={"steps":2}.
// Ordinary admit -> peering -> assign_for(consumer) -> complete -> report.
```

Configure matching pins/scopes at origin and executor. Do not derive a trusted
expected pin from untrusted received bytes. New products register their own
reviewed catalogs; no product catalog is bundled in Coglet production code.

## Acceptance boundaries

`work_catalog` cases in the actual `work_router` integration target exercise
registration/contract, unknown pin/kind/scope/schema, current registrar grant,
real authenticated iroh assignment/completion/report, original-ID conflict,
single terminal, cancellation, independent Store reopen and nonretryable unknown.
Existing WorkRouter, live-poll, adapter and browser tests remain regression gates.
These are generic library/transport proofs, not a product-native executor,
provider terminal acknowledgement, or enrolled product deployment claim.
