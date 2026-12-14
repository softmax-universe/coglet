# Face authorized work: bounded follow-up sequence

This is an implementation plan, not a new grant or an amendment to the frozen
intent catalog. The design of record is [ADR-0051](adr/0051-face-authorized-work-handoff.md),
including its superseding actor-granted amendment, and [ADR-0010](adr/0010-speech-heard-truncation-and-work-handoff.md).
Voice-only S1 acceptance is independent and is not reopened here.

## Reuse the merged foundation

Steel-Thread Part 1 (PR #320) already supplies closed request/assignment/report/
completion/cancellation schemas and the digest-pinned intent catalog. Its current
request kinds are `ask`, `remember`, and `recall`. The historical `do/app/text`
proposal later in ADR-0051 is superseded; `do` is still unavailable. Do not create
a second permissive catalog, change historical catalog identities, or treat
acceptance of a profile map as executor authority.

The Rust WorkRouter is implemented in
[`work_router`](../crates/coglet-hub/src/work_router/mod.rs), with original-action
custody in [`adapter.rs`](../crates/coglet-hub/src/work_router/adapter.rs) and an
opt-in installed adapter in [`work_service.rs`](../crates/coglet-hub/src/work_service.rs).
Reuse these components rather than introducing a parallel executor. Their exact
owner/executor/request/turn/call/work-epoch/deadline tuple and authenticated Witness
pins are retained independently from caller claims. Pinning a link installs no grant.

A successful empty operation output means admission, not successful external work.
A terminal receipt and its audit must persist atomically before any success
acknowledgement or report. A failed local receipt/audit write is an operational
failure, not malformed remote input: preserve the staged authenticated report for
recovery. Exact original-action retries may replay retained admission metadata;
they do not invoke an executor or restore disclosure authority.

The Store `take_report` primitive can return the same retained terminal under
current authority more than once. It is not the provider's single-result ledger.
Do not replace that behavior with arbitrary completion injection or infer a new
terminal outcome from a repeated read. The adapter/Face/provider boundaries must
separately prove one terminal publication. After an unknown terminal, a late
retained executor report is audit-only, never a replacement success or redispatch.

## Existing work ownership

- `t_a55c232a242643a0`: this bounded catalog/consumer/custody follow-up.
- `t_24be31fb95aa4ebc`: merged ADR-0049 extension catalogs; catalog presence is not
  registered consumer authority.
- `t_97df5797bcec47e7`: S4a browser adapter, merged as PR #306. The selected first
  target is `browser.*`; S4b is not a prerequisite for browser-only work.
- `t_6e15e1311ae34dee`: S4b `mcp.*`, separate adapter owner.
- `t_bcbe02dfb5974fb4`: S5b `macos.step`, separate adapter owner.
- `t_01a221895475b308`: M1b hosted memory/fast-loop/runtime wiring and qualification.
- `t_c40d19f98d954077`: Steel-Thread Part 2 live Mac/provider/release integration.

The latter two own remaining memory/reasoning and live integration work; do not
create duplicate writers or call their component receipts product acceptance.
[ADR-0048](adr/0048-scoped-memory-query-boundary.md) now has actor-authorized write
and replay amendments. Those supersede the older administrator-only proposal,
but still require exact actor/owner/scope and independent return-disclosure checks.
They do not make speech permission a memory or model grant.

## Dependency sequence

Each implementation leaf owns one PR, independent exact-head review, required
green CI and main merge queue. A live deployment is a rollup prerequisite, not a
reason to block portable contract/implementation work.

1. **Existing-contract receipt custody.** Qualify durable complete/expiry/cancel
   rollback and return-ingest recovery. Keep source/owner/turn/call/epoch and
   retained executor provenance unchanged. Denial must not manufacture success,
   consume authenticated reports on a storage failure, or erase pending evidence.
   This does not enable any new work kind.
2. **Browser-only contract review, dependent on the frozen foundation, not S4b.**
   The [contract-only browser amendment](face-browser-do-contract.md) selects the
   exact reserved `browser-work` consumer, alias `browser`, finite `open URL`
   language, independent open/keep grants and receipt/disclosure policy. It does
   not register that consumer or enable `do`; historical natural-language
   do/app/text is not the accepted vocabulary. Preserve the owner's selection of
   ADR-0049 companion adapters. The existing `fast-loop-work` consumer remains
   ask/remember/recall-only. Unsupported requests fail honestly, not via a native
   shell/model loop. Contract review must precede canonical catalog/Face changes.
3. **Contract/catalog and consumer implementation, dependent on step 2 review.**
   Coordinate canonical `spec/` artifacts and Face `coglets/` changes with their
   owners. A `crates/*`, `docs/*`, `catalog/*` touch-set alone cannot enable Face
   `do`: the canonical intent catalog lives in `spec/catalogs/`, not `catalog/`.
   Retain old pinned artifacts for old WALs. Register/install the actual consumer
   under its own grants; ordinary `intent.assign` and `intent.complete` remain
   mandatory. Do not treat a configured executor string or a test consumer as
   production registration. No adapter-to-model or provider-to-native shortcut.
4. **Portable joined custody, dependent on step 3.** Prove exact consumer-only
   assignment and runtime-stamped completion provenance, admission refusal,
   original-action dedup/conflicting reuse, crash before/after entry, and
   nonretryable unknown/late audit-only reconciliation through ordinary granted
   actions/events. Close durable assign/report receiver-ack recovery before any
   claim of reliable delivery. Keep unsupported/private paths fail-closed.
5. **Native Face/browser/provider qualification, dependent on step 4 and the
   appropriate installed product boundary.** Coordinate outside the fenced Mac
   files. Prove a real registered consumer's actual browser operation, retained
   completion/report, and exactly one SDK-admitted result for the original
   provider function. Preserve browser control/sensitive separation, native
   `browser.commit` consent, origin policy, no guest JS, sensitive-field refusal,
   Stop and real browser enrollment. The merged browser adapter alone does not
   establish that deployment or combined browser/Face catalog composition.
6. **Additional targets, only after their own reviewed grants and gates.** MCP and
   macOS are later companion targets, not implicit browser grants. Retain their
   host classification/native confirmation and Escape/Stop requirements. Reuse
   the memory/reasoning owners above for ask/remember qualification rather than
   silently enabling them alongside browser work.

No step claims background work survives a turn. Next `speech.start`, barge-in,
revocation and lifecycle termination fence publication and request ordinary
cancellation. Cancellation cannot undo an external effect. Unknown outcomes stay
nonretryable; reconciliation does not speak into a successor conversation.

## Required proof boundaries

These are acceptance obligations, not assertions that a test name or green
component suite establishes native/provider qualification.

| Gate | Existing implementation/test location | Remaining boundary |
| --- | --- | --- |
| IntentCatalogContractTests | `spec/tests/test_intent.py`; Rust `peering_intent_contract` | Reviewed browser do amendment, both schema oracles and exact catalog bytes; no permissive aliases |
| IntentWorkAdmissionTests | Rust `work_router`, `work_adapter_custody`, `work_router_live` | Actual browser consumer registration and independent grants, not a synthetic test identity |
| ReceiptTests / IntentWorkReceiptTests | Rust `work_router`, including `support/work_receipt_durability.rs` | Real consumer invocation and installed assign/report receiver acknowledgement, not just Store/iroh custody |
| FaceIntentReportTests | `coglets/face/tests/authorized_work.rs` and existing default tool tests | Browser do mapping and joined authenticated report provenance |
| FaceAsyncAcknowledgementTests | Existing Face working-is-nonterminal behavior | Delayed real execution, no started provider result, one terminal, next-turn/barge/revoke disclosure fences |
| FaceUnavailableWorkTests | Existing unconfigured/unsupported Face tool tests | Keep unavailable until corresponding full gates pass; missing browser consumer/catalog/grant and lost link controls |
| RuntimeAuthorizedFaceWorkTests | Existing compiled-Face native regression uses a synthetic executor | Actual independently granted browser consumer and native/provider return path; synthetic WAT is not this proof |

Focused portable commands for the unchanged contract and custody boundary:

```
cargo test --test integration --test work --locked -p coglet-hub   -- peering_intent_contract:: work_router::
cargo test --test work --locked -p coglet-hub     -- work_adapter_custody:: work_adapter:: work_router_live:: work_service::
```

Run logs and exact-head review/CI evidence belong in PR comments or card
attachments, not appended qualification commits. No grants, catalog bytes,
consumer registration, provider result injection or Mac activation are introduced
by this plan.
