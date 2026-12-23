# ADR-0068: Harmless steps in Chrome need no approval

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0049 and ADR-0057 (Chrome tasks)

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
- A button without a type and without a form is judged by its name, and refused if the name
  doesn't say that it is harmless. A link that opens a page is judged by its whole name.
- A `GET` search form of the page's own origin may be sent by Enter or its button.
- A dialog is closed to the planner only if it is about a password, code or payment.
- After each batch of steps the planner is told to do what is still open, not to offer it.

Everything else in the barrier stays: sending, buying, deleting, signing in, uploads and
every other submit still need a commit with its own card, or the person's own click.

## Alternatives

- A card for these steps too: a second yes for what the person just asked for.
- Letting the planner decide which steps are harmless: page text could talk it into one
  that isn't. The extension decides, whatever the planner thinks.

## Consequences

- A page can give a harmful button a harmless name. Names were the only sign before as well,
  and the network rules for tabs in a task still stop what such a button would send.
- A search puts the words in an address on that site, as opening the address would.
- Text in dialogs that are not about secrets now reaches the model provider.
