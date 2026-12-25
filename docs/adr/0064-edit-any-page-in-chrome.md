# ADR-0064: Edit any page in Chrome

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0049 (companion adapters) and ADR-0057 (Chrome tools for the paired router). Amended by ADR-0066 (kept edits) and ADR-0073 (approved scripts)

## Context

Asked to make a website darker, Softmax said it could not restyle it and suggested a dark-mode
extension. The owner wants to be able to go to any page and rewrite it as needed: what Chrome
extensions do to pages, and what people do when they edit one. The only operation that changed a
page was `hide`, for banners and ads.

ADR-0049 forbids a guest's JavaScript in a page. That stays.

## Decision

- **`browser.edit`** takes 1 to 20 edits: a look for the whole page, a style sheet, styles, texts,
  words everywhere, HTML, removals, moves, copies and undo. Parts are named by refs, or by an XPath
  with the rules of ADR-0062.
- CSS and HTML are data. The browser parses them without a window, and fixed extension code copies
  only listed rules, elements and attributes into the page.
- **Nothing new is loaded.** CSS and HTML can send page text to a stranger through an address. So CSS
  cannot name one, and HTML can use only links to the same site or already on the page, and images
  already on the page.
- **Controls stay honest.** The planner reads page text, and another person may have written it, as in a
  mail or a comment. That text must not get Softmax to turn "Delete" into "Reply". After each edit,
  the extension compares the controls that submit, send, buy, delete or take a secret with how they
  were, and takes the edit back if one is disguised. A part that holds such a control may be
  removed, unless it is the last one of its kind that buys, pays, authorizes or takes a secret. The barrier
  for steps also remembers what a control said before an edit. Style rules for a passing state, such as
  `:hover`, may change colours only, slow changes are left out, and rules for another window size are
  checked as if they applied.
- New parts have no scripts, buttons or fields, and the page does not hear clicks on them.
- No approval is asked. An edit changes only what this person's tab shows, can be undone, and goes
  away on reload. Softmax's own approvals are drawn by the app, so no edit reaches them.
- Removed parts are hidden and not taken out, because sites built with React fail when their nodes
  disappear. A part can still be moved for real, because a copy would lose its buttons. A React site may
  fail over that later, until it reloads.

## Alternatives

- **Scripts, as user script managers run them.** They could do more, such as working widgets, and also
  send requests, press buttons and read secrets, past every check in ADR-0049. This stays the owner's choice.
- **Only a fixed list of looks.** Safe, but it covers dark mode and little else.
- **CSS as it is.** A `url()` with an attribute selector can read a page and send it out.

## Consequences

- An edit lasts until the page reloads. Keeping edits for a site needs storage and a place to see and
  remove them, and is a separate decision.
- The check on controls is a heuristic with English words. It looks at up to 300 controls, as the page
  is at that moment. A page that changes later is not checked again.
- Frames from other sites and closed shadow trees stay out of reach.
- `dark` turns colours around with a filter and turns photos back. Strong colours in photos get duller.
- No automated test measures how well a model edits pages.
