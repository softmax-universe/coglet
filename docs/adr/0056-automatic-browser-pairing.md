# ADR-0056: Pair the browser extension automatically

- Status: Proposed
- Date: 2026-12-22
- Supersedes / superseded by: Amends ADR-0049's "requested only on explicit user opt-in" for Chrome Native Messaging only

## Context

ADR-0049 and `browser-mcp-macos.md` let the Mac app install a browser's Native
Messaging manifest only after the person turned that browser on in Settings. So
someone who installed the extension still had to find a switch in the app before
anything worked. The person already states their intent by installing the
extension, which Chrome confirms with its own permission prompt.

## Decision

When the app launches or becomes active, it pairs with every browser that is
installed, has a pinned Team ID and a pinned extension ID, provided that:

- the app itself is team-signed (an unsigned build could never authenticate a peer);
- no choice is stored yet. Pairing stores one, and so does the switch in Settings,
  so "off" lasts until the person changes it. There is one record for all browsers,
  which is enough while only Chrome is pinned. Make it per browser before pinning a
  second one;
- the app isn't running as a preview, UI test or headless host.

Pairing means opening the private socket, writing the manifest, and accepting the
pinned extension. On later launches the manifest is rewritten, because the app may
have moved.

Unchanged: Softmax can use no site until the person allows it (ADR-0060 moved that
choice from a list in Settings to Chrome's own permission),
`browser.commit` always shows native confirmation, both ends check code signatures,
the socket and token are private, and `softmax://connect/<browser>` only opens
Settings.

## Alternatives

- Keep the switch and link to it from the extension: one more step, and it
  protects nothing that the person's choice of sites does not.
- Let the `softmax://` link turn the browser on: any web page can open that link.
- Ask in a dialog at launch: it would interrupt people who never use the extension.

## Consequences

- The private socket and token now exist by default on a Mac with Chrome. Before,
  only people who turned Chrome on had them. A peer still needs the pinned host
  signature, the same user, and the token.
- The app writes one file into Chrome's `NativeMessagingHosts` directory without
  asking. Turning Chrome off in Settings removes it. Deleting the app leaves it
  behind, pointing at a missing program, which Chrome treats as not installed.
- Pairing alone reveals no browsing: the one read the app sends after connecting is
  `browser.tabs`, which lists only a task's own tabs, and there is no task yet.
