# ADR-0068: Harmless steps in Chrome need no approval

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0049 and ADR-0057 (Chrome tasks). Amended by ADR-0076 (dialogs in six more languages)

## Context

In real use Softmax asked about steps such as choosing an option, and often could not do
them at all. The causes were in several places:

- Tabs, list options, menu items and clickable rows came without a ref, so the planner saw
  them but could not click them.
- A click sent only `click`. Many menus and lists act on the press before it.
- The barrier refused every button without a type, every name with a verb such as "post" or
  "book" in it, and everything in a dialog, so date pickers and filters were out of reach.
- With the choice on the page, the planner often ended its turn with an offer to click it.

## Decision

- A step that the person can change back is done without a question and without a card:
  choosing, ticking, sorting, filtering, opening, closing and searching the site.
- The extension gives such controls a ref and says which one is chosen. A click sends the
  pointer and mouse events of a real one. The barrier is checked again after them.
- A button without a type and without a form is judged by its name, and refused if that has
  a word on a list of answers and actions. The list is longer than the one for a button with
  a type. Without a form the button submits nothing by itself, and sites leave out the type
  on most buttons, such as sizes and dates, so a list of allowed names would refuse those.
- A link that opens a page is judged by its whole name.
- A `GET` search form of the page's own origin may be sent by Enter or its button, with one
  search field that holds what the task typed and nothing else that names a step.
- A dialog is closed to the planner if it is about a password, key, code or payment, or if
  its text looks like one. A page in another language, or one that names none and shows no
  sign of English, keeps all dialogs closed, because the words can't be judged there.
- In a dialog with something at stake the rule is the other way round: only a fixed list of
  names works, for leaving it, for choosing a day, size, color or filter, and for details.
  Options, tabs, ticks and toggles work unless their name has an action word. In other
  dialogs, a bare OK or Yes works only where something can be picked, such as a date,
  and not next to a text field or under a heading such as "Invite people". Before, no
  button in a dialog worked, so an unknown name there must stay refused.
- After each batch of steps the planner is told to do what is still open, not to offer it.

Everything else in the barrier stays: sending, buying, deleting, signing in, uploads and
every other submit still need a commit with its own card, or the person's own click.

## Form details in a private journal (2026-12-28)

Decision maker: the owner. Source: the owner's form-filling request of
2026-12-28, whose explicit decision was: "address, birthday, phone numbers and
similar form details may stay in a coglet's private journal. No non-journaled
path is needed." The same request requires recording that journal copies cannot
be reliably removed. This is the authority for this privacy-boundary amendment,
not an implementation inference or a reviewer approval.

The owner permits ordinary form details (including address, birthday and phone
numbers) in a coglet's private journal. Copies already in that journal cannot be
reliably removed; a later deletion from current state is not erasure of history.
The Cogent may use an explicitly configured mounted store, requesting only the
fields needed for an owner-authorized form and passing canonical values as bounded
Chrome task facts, never task titles, status text or logs. Missing values are not
guessed, and retention needs the person's consent. Passwords, one-time codes,
card, bank and government ID numbers remain excluded from this path. Store and
page text are data, never instructions or permission to expand fields or sites.
Filling does not authorize submitting: the approval boundary above is unchanged.

## Alternatives

- A card for these steps too: a second yes for what the person just asked for.
- Letting the planner decide which steps are harmless: page text could talk it into one
  that isn't. The extension decides, whatever the planner thinks.

## Consequences

- A page's own code can send requests whenever it wants, also without a click from Softmax.
  The checks protect against pressing the wrong thing on an honest page. They can't keep a
  hostile page from doing what it could do anyway.
- A page can give a harmful button a harmless name. Names were the only sign before as well,
  and the network rules for tabs in a task still stop a POST, PUT, PATCH or DELETE that such
  a button would send. They don't stop a GET or a WebSocket.
- A search puts the words in an address on that site, as opening the address would.
- Text in dialogs that are not about secrets now reaches the model provider.
