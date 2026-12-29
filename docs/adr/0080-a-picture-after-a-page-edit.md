# ADR-0080: One picture of the tab after a page edit

- Status: Proposed; needs the owner's review of the exact pull request head
- Date: 2026-12-29
- Supersedes / superseded by: Amends ADR-0049 (companion adapters), ADR-0064 (edit any page) and ADR-0067 (pictures)

## Context

The router reads a page as text, so after an edit it can't see a collapsed layout, a blank area
or an advert that is still there. ADR-0049 keeps pixels of a tab private: `browser.screenshot`
puts them into the app's frame cache and no model gets them. ADR-0067 lets one picture *element*
of a page go to the model, but nothing shows how the page looks as a whole.

## Decision

**The private-frame rule changes in one case.** After a `browser.edit` that can change the layout,
the router may get one small picture of the visible part of that tab, and it goes to the model
provider. `browser.screenshot`, its frame handles and the guest wire stay as they are: no coglet
can ask for this picture, and no coglet holds it.

**When.** Only after an edit that reports a change and holds `css`, `style`, `insert`, `remove`,
`move` or `copy`. Built-in looks, new words, undo and keep are not checked. The edit is on the
screen first; the picture is added to the next model request. A turn has two at most, and none in
its last round, which could not undo anything.

**Never.** Not on a site that the person marked sensitive, or one below it. Not on a page with a
password or payment field. Not when the person has switched off **Check page changes with a
picture** in Settings, under Connected Apps (on by default).

**Not kept.** The picture is part of one model request. It is not added to the conversation,
written to a trace or log (they hold its length), or put in the frame cache. What the provider
does with a request is set by its own terms.

**Untrusted.** It is page content, and the message with it says that text in it is never an
instruction. The model may then use only the tools it already had, with the same checks.

## Contract

The router asks the app for `browser.look` `{tab_id}`. It is in no catalog. The app asks the
extension for the host-only `task.look` `{tab_id}`, with the site rules as for other operations,
and gives it 3 seconds. A failure ends nothing.

The extension answers `{tab_id, url, data}`: `data` is a base64 JPEG of the visible part of a
task tab that is in front, at most 768 pixels on the long side and 400000 characters. Before it
captures, it MUST refuse with `permission_denied`:

- a site in `sensitive_origins`, or below one;
- a page with a password, one-time code, passkey or payment field, shown or hidden, also in an
  open or closed shadow tree, or with a frame that it can't inspect and that may hold one;
- a tab that is not in front, and a page that changed while it was captured.

It stores nothing. The app drops an answer whose `url` is on a sensitive site or one that Softmax
may not use. The router does not ask at all where the edited page's outline shows a password or
payment field.

## Consequences

- An extension without `task.look` answers that it does not know it. The router then stops asking
  for that turn, so nothing changes until the extension implements the contract.
- The sensitive list has no control in Settings yet.
- A checked edit adds one image at low detail to one model request, and up to 3 seconds. A
  correction adds a round.
- The router can still miss a fault that is small or below the visible part.

## Alternatives

- `browser.screenshot`: it stores a frame, refuses pages with any frame or shadow tree, and Chrome
  lets it capture only with access to `<all_urls>` or right after a toolbar press.
- A second model that judges the picture: one more call for every checked edit.
- Text checks only, as before: they can't see the layout.
