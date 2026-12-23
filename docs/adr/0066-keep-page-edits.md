# ADR-0066: Keep page edits for the next visit

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0064 (edit any page in Chrome)

## Context

Edits go away when a page reloads. The owner wants what Chrome extensions give: a site that is dark,
or without its sidebar, each time it is opened. ADR-0064 left storage and a place to see and remove
edits to a later decision.

## Decision

- **A `keep` edit** stores all edits made so far on the page as one named entry, for that address or for
  the whole site. The planner sends it only when the person asks for something lasting.
- **`browser.kept`** lists the entries, and switches one on or off or removes it. The extension's settings page
  shows the same list with the same buttons, so nobody needs Softmax to get a site back. `undo` on the page
  removes the entry's edits too.
- **What is stored is data, not trusted.** Each edit runs through the checks of ADR-0064 on each page, from its
  text on. When a control that sends, buys, deletes or takes a secret appears later, or comes into view, all edits are
  taken back and checked again with it. An edit that fails is left out until the next load.
- **Refs become places**: a path, the tag, and short digests of the words and the class. If the words match in
  one part, that part is taken. If not, the path counts only with an id, or a class that no part beside it has. New text goes
  only where the old words are the same. Otherwise the edit is left out, because a wrong part is worse than none.
- A script of the extension runs from the start of the page, only on sites with an entry that is on. Looks and
  style sheets come first, so a dark page does not flash white.
- Entries stay in the extension's storage on this computer. They hold the HTML and texts that Softmax wrote
  and no words of the page, except in what Softmax wrote. Private windows store nothing. When a site
  becomes blocked or sensitive, its entries are switched off.
- Limits: 50 entries for a site, 200 in all, 512 KB for one and 6 MB together.

## Alternatives

- **Storage in the app.** Then kept edits would work only while the app runs and is connected.
- **Chrome's synced storage.** It holds 100 KB, and would send the entries to Google.
- **Replaying the request to the model.** Slow, costs money each visit, and changes the result each time.

## Consequences

- Kept edits work while Softmax is not running.
- For a moment, up to 0.3 seconds on a new page and up to 10 on one that keeps changing for long, a kept style can hide
  a control that has just appeared. While a page still loads, looks and style sheets are not checked against its
  controls yet.
- Sites that change their structure lose edits to single parts. Looks and style sheets last longer.
- A tab that was open while the extension updated follows the list again only after a reload.
- Kept edits still have no buttons or scripts of their own. ADR-0070 allows scripts, but not kept ones.
