# ADR-0082: Turn the extension on from an explicit native click

- Status: Proposed
- Date: 2026-12-30
- Supersedes / superseded by: Amends the off-state boundary in ADR-0049

## Context

The extension keeps its own toolbar off switch across restarts. An authenticated
native connection alone says nothing about that switch. The capability contract
currently admits only task cleanup while off, so a setup UI cannot truthfully
offer a native one-click enable. A model's request or a page must never undo the
person's off choice.

## Decision

Amend [the browser capability](../../spec/capabilities/browser-mcp-macos.md#native-extension-switch-adr-0082)
with private `extension.status` and `extension.enable` records, not guest catalog
operations. The only additional off-state actions are a fixed status read and
a one-way switch enable after a fresh local-only person click and native consent.
Keep native authentication, browser pairing, origin/data permission checks,
Stop, task ownership and all other off-state restrictions intact. Enabling never
restarts stopped work and never happens automatically.

Opt-in `context.disabled_reasons: true` permits a small fixed set of disabled
error reasons with the existing code and message. Old clients receive the old
closed error record; new clients still accept old reason-less errors.

## Alternatives

- Keep toolbar-only enable. This remains the fallback for older or unavailable
  extensions, but native setup cannot offer a working enable button.
- Let task.begin or reconnect turn the extension on. Rejected: these have no
  explicit person gesture and would erase a durable off choice.
- Add a guest capability for enable. Rejected: neither a model nor a page may
  authorize changing this switch.

## Consequences

This is a narrowly scoped change to the off-state security boundary, requiring
exact-head protected-path review before merge. This proposal records no owner
approval. It changes no credentials, pinned identities, grants, catalog entries,
public CBOR schemas, release or deployment. The existing private native JSON
protocol and Swift validators own these records. Consumers stay compatible
without upgrading together: old extensions are unsupported/manual, and new
extensions keep old errors unless the native caller opts in. A merged contract
is not a qualified or installed consumer implementation.

## Verification

`BrowserExtensionControlTests` covers strict native requests/results, guest
refusal, the complete native off-state operation set, opt-in fixed error pairs,
legacy errors, consent decline, unsupported peers, Stop during held consent and
no task restart. Existing `BrowserBridgeProtocolTests` covers authenticated
socket/peer validation. Extension consumers must additionally qualify durable
writes, restart, Stop/toolbar races and model/page isolation against the real
background handler before offering native enable. The normative capability
lists the required consumer checks and manual fallback.

## Approval

Pending independent security and exact-head owner review. No merge or activation
is authorized by this document.
