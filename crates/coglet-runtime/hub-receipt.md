# Device `hub.receipt`

`DeviceHandler` serves router 2.0 `hub.receipt {operation_id}` for admitted
lifecycle/receiver mutations and filesystem patches (`src/receipt.rs`).
`hub.status`, `manage.read` and `manage.tail_log` are observations, not mutation
receipts. Positive action execution and complete protocol conformance remain
separate acceptance gates.

## Contract a poller can rely on

| Situation | Reply |
|---|---|
| Original actor/ticket/target, current receipt and original-method authority | Exact retained receipt |
| Unknown ID, other actor/ticket/target, or missing original-method authority | `not_found`, without existence disclosure |
| Missing current receipt scope/grant, unpinned target or wrong peer | `permission_denied`, independent of ID existence |
| Missing/invalid operation ID or missing actor | `invalid_argument` |
| Same ID with changed intent on the original mutation method | `conflict` from that mutation, not a new receipt |

A mutation receipt is `{operation_id, state, step, error}`. It does not attest a
live generation or executable. Observe current `hub.status.live_tree` and
`generation` separately; neither a status match nor local queued custody proves
an original mutation applied.

## State and persistence

- Lifecycle and receiver effects retain original intent, actor/ticket/method and
  receipt in the runtime WAL. An authorized identical retry does not reexecute
  or rewind later state. An applied receipt's step is not greater than the
  subsequently observed committed runtime step; the two reads are not atomic.
- `hub.stop` can retain `queued` while a detached guest owns its original
  attempt. It already fences new execution but cannot claim safe completion
  before authoritative journal reconciliation. The same reconciliation boundary
  finishes the stop receipt. Unknown outcomes remain fenced across reopen.
- `manage.patch` commits original signed bytes, request, grant/delegation pins
  and queued admission to SQL. Preinstall completion atomically retains root
  staging, watermark, audit and its ORIGINAL terminal receipt, without a live
  WAL/private namespace/guest. Install consumes that exact applied root.
- Installed patch completion publishes the serialized runtime WAL code cut and
  original receipt before SQL mirroring. A failed mirror does not authorize a
  second cut or ID. The owned recovery driver reconciles original custody after
  reopen. Pre-effect queued SQL custody and already-applied WAL custody are
  distinct crash cases.
- Authority expiry/revocation or stale original pins terminalize an unattempted
  preinstall patch negatively; a superseded original cannot borrow a successor's
  boundary. Preinstall cancellation owns its own receipt and cancels the exact
  original queued patch under shared SQL custody. A reply timeout alone does
  not revoke admitted durable work or fabricate failure.
- Reads never execute or retry a mutation. Original scope is checked before
  disclosure, with current method authority and fresh trusted time. Scope-free
  historical receipts are not disclosed. Cross-ledger ID collision checks remain
  mandatory, including retained historical custody.

## Historical custody is not a wire alias

Retired artifact and receipt rows remain immutable recovery evidence.
The read-only `AcceptedRefStore::push_receipt_for_scope` still checks the
original historical method's current scope/grant, exact original owner and
trusted expiry under one SQL snapshot. The device does not reinterpret that
scope as patch authority or rewrite retained signed/WAL/SQL bytes. Unresolved
or corrupt retired mutations fence startup; no historical transfer admission or
completion driver remains. Remaining representation retirement is tracked in
the core ledger, not waived by these notes.

## Named qualification

These tests are in `tests/device_lifecycle.rs` unless stated otherwise:

| Requirement | Test |
|---|---|
| Original scope and immutable receipt | `hub_receipt_original_scope_roundtrip` |
| Actor/ticket/target/original-grant privacy | `hub_receipt_denies_cross_identity` |
| Cross-ledger IDs survive reopen | `hub_receipt_git_and_lifecycle_ids_conflict_across_ledgers_and_restart` |
| Changed method/ticket intent | `hub_receipt_conflicting_intent_typed` |
| Install retry cannot borrow scope or stop ID | `hub_receipt_install_retry_cannot_borrow_scope_or_reuse_stop_id` |
| Terminal retry without another effect | `hub_receipt_identical_retry_no_reexecute` |
| Actual queued original-ID daemon death | `hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install`, `installed_push_crash_reconciles_exactly_once` |
| Queued custody without a cut | `hub_receipt_queued_never_applied_without_boundary` |
| Receipt shapes and malformed requests | `hub_receipt_request_validation_and_fixtures` |
| Preinstall completion without live code | `hub_receipt_preinstall_original_push_completes_before_install` |
| Retry/reopen retains one intent/audit/cut | `hub_receipt_original_push_retry_retains_single_boundary` |
| Post-admission authority changes | `hub_receipt_preinstall_rechecks_authority_after_queued_admission` |
| Superseded root owns its failure | `hub_receipt_preinstall_superseded_original_never_borrows_new_boundary` |
| Missing async recovery executor refuses startup | `hub_receipt_constructor_refuses_missing_recovery_runtime` |

The actual queued-death tests use test-local SQL pre-effect faults, observe wire
QUEUED before owned cogletd SIGKILL, reopen original storage, reconnect with
fresh authentication and require the SAME original ID terminal exactly once.
A handler panic/reopen or SQL mirror of an already applied WAL is separate proof.
See [B1 evidence](https://github.com/softmax-universe/coglet/blob/f91bf295ada3e4b2dcb470e4bbfc6e5c36c16ec6/docs/evidence/adr0031-b1-c330.md),
[C1 cancellation evidence](https://github.com/softmax-universe/coglet/blob/f91bf295ada3e4b2dcb470e4bbfc6e5c36c16ec6/docs/evidence/adr0031-c-cancel.md), and the
[ADR-0031](../../docs/adr/0031-manage-port-and-filesystem-patches.md) for the
decision; exact source, commands and remaining whole-card gates live on the owning card.

Fixture names ending in `-unknown` test an unknown field, not an unknown ID.
Malformed envelopes invoke the production handler directly because Session
refuses to send them. Ordinary scope positives/negatives use real iroh.
Never advance a deployment saga on a queued child or substitute install success
for the original patch receipt.
