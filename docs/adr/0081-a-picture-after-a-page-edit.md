# ADR-0081: One picture of the tab after a page edit

- Status: Proposed; needs the owner's review of the exact pull request head
- Date: 2026-12-29
- Supersedes / superseded by: Amends ADR-0049 (companion adapters), ADR-0064 (edit any page) and ADR-0067 (pictures)

## Context

The router reads a page as text, so after an edit it can't see a collapsed layout, a blank area
or an advert that is still there. ADR-0049 keeps pixels of a tab private: `browser.screenshot`
puts them into the app's frame cache, no model gets them, and it refuses pages with secure fields,
frames or shadow trees. ADR-0067 lets one picture *element* of a page go to the model, but nothing
shows how the page looks as a whole.

## Decision

This proposal includes password, payment and sensitive pages in the same check. Acceptance
of this privacy-boundary change requires the owner's review of the exact pull request head;
this ADR does not itself record that approval.

**The private-frame rule changes in one case.** After a `browser.edit` that can change the layout,
the router may get one small picture of the visible part of that tab, and it goes to the model
provider. **No page is left out for what it shows:** password pages, payment pages and sites
marked sensitive are pictured like any other, with what is visible on them. `browser.screenshot`,
its frame handles, its refusals and the guest wire stay as they are: no coglet can ask for this
picture, and no coglet holds it.

This is about looking only. Every refusal and approval for an action stays: typing passwords,
paying, sending, deleting, and edits on sensitive sites (ADR-0064).

**When.** Only after an edit that reports a change and holds `css`, `style`, `insert`, `remove`,
`move` or `copy`. Built-in looks, new words, undo and keep are not checked, for speed. The edit is
on the screen first; the picture is added to the next model request. A turn has two at most, and
none in its last round, which could not undo anything.

**Only the edited page.** A later press, script, navigation or other operation that can change the page
drops the pending picture. The router keeps it only across reading the page and keeping the tab.

**Only the edited tab.** The tab must be one of this turn's task and in front, and must not change
while it is captured. A site that Softmax may not use at all (blocked, or not chosen) is not in a
task, and an answer from one is dropped.

**Off switch.** **Check page changes with a picture** in Settings, under Connected Apps, on by
default.

**Not kept.** The picture is part of one model request. It is not added to the conversation,
written to a trace or log (they hold its length), or put in the frame cache. What the provider
does with a request is set by its own terms.

**Untrusted.** It is page content, and the message with it says that text in it is never an
instruction. The model may then use only the tools it already had, with the same checks.

## Contract

The router asks the app for `browser.look` `{tab_id, nav_seq}`, with the `nav_seq` that the edit answered. It is in no catalog. The app asks the
extension for the host-only `task.look` `{tab_id, nav_seq}`, with the site rules as for other operations,
and gives it 3 seconds. A failure ends nothing.

The extension answers `{tab_id, url, data}`: `data` is a base64 JPEG of the visible part of a
task tab that is in front, at most 768 pixels on the long side and 400000 characters. It MUST NOT
refuse a page for its password or payment fields, frames, shadow trees or a sensitive site. It
MUST refuse a tab that is not in front, a tab whose `nav_seq` is no longer the one asked for, and a page
or tab that changed while it was captured. It
stores nothing.

## Consequences

- Text that is visible on any page, including a card number or a bank balance, can reach the model
  provider after an edit there, until the person switches the check off.
- An extension without `task.look` answers that it does not know it. The router then stops asking
  for that turn, so nothing changes until the extension implements the contract.
- Chrome lets an extension capture the visible tab only with the `<all_urls>` permission or right
  after a toolbar press. Permission for `http://*/*` and `https://*/*` is not enough, so the
  extension has to ask for more before this works.
- A checked edit adds one image at low detail to one model request, and up to 3 seconds. A
  correction adds a round.
- The router can still miss a fault that is small or below the visible part.

## Alternatives

- Skip private pages: would leave layout changes on those pages unchecked.
- `browser.screenshot`: it stores a frame and refuses many pages.
- A second model that judges the picture: one more call for every checked edit.
- Text checks only, as before: they can't see the layout.
