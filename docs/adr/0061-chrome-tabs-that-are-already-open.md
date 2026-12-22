# ADR-0061: Work in Chrome tabs that are already open

- Status: Accepted
- Date: 2026-12-22
- Supersedes / superseded by: Amends ADR-0057 (Chrome tools for the paired router)

## Context

Under ADR-0057 each turn could act only in tabs that it opened itself. "Sort this page"
or "now show me the second one" had to open the page again, which loses a filled-in form,
a search or a place in a list. The browser capability already allowed a host to join the
person's tab, and the extension could do it, but nothing in the app asked for it.

## Decision

- The app offers the paired router two more operations. `browser.use_open_tab` takes the
  tab in front. `browser.continue_tab` takes one from an earlier turn. Both exist only on
  this route and are not guest operations.
- The open tab may be private, so the planner is told to use it only for a request about
  that page. The app also enforces that it comes before anything else is read from Chrome
  in the turn. After that, `browser.continue_tab` gives back only tabs that Softmax opened.
  A page that was read therefore cannot ask for the person's own tab.
- There is no card. The person asked for it in the same turn, the tab shows the Softmax
  group while it is in use, and Stop works as before.
- It stays the person's tab. Softmax cannot close it or load an address in it, though a
  link it clicks there can lead elsewhere. The tab gets its old group or pin back, unless
  the person moved it in the meantime.
- The app names its own last 8 browser tasks when it asks for an earlier tab. The
  extension gives back only a tab that one of them kept or joined, and that the person has
  not closed or moved. If it is the person's own tab, it must still be on the same site.
- Between turns nothing is held: no control, no network barrier and no approval. History
  and cookie approvals still end with the turn.
- Blocked sites, Chrome's site permission, the approval cards and the ban on submitting,
  sending and buying apply in these tabs as in any other.

## Alternatives

- A card before each use of the open tab: a second yes to what the person just asked for.
- Matching words such as "this page" in the app: it would refuse many plain requests and
  still pass some wrong ones.
- One browser task for the whole conversation: control and the network barrier would stay
  on the person's tabs between requests.

## Consequences

- The text of the open page reaches the model provider, like any page Softmax reads. Only
  the planner's judgement decides whether a request is about that page.
- While a turn uses the person's tab, the page cannot send `POST` or similar requests. A
  page that saves by itself, such as a mail draft, may fail to save until the turn ends.
- For the turn and 30 seconds after, the person's own downloads from that site are
  refused, as for any task tab.
- An earlier tab can be lost when Chrome or the app restarts. The planner then opens the
  page again.
- An extension from before this change cannot do either, and the app says that it needs
  an update.
