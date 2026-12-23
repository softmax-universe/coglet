# ADR-0065: Find and tidy the person's own tabs

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0061 (Chrome tabs that are already open)

## Context

"Which tab is playing", "close the duplicates" and "group my trip tabs" are common
requests. Softmax could use only the tab in front and the tabs it had opened.

## Decision

- The app offers the paired router `browser.list_tabs` and `browser.arrange_tabs`. The
  extension answers them as `task.list_tabs` and `task.arrange_tabs`. Like joining an open
  tab, they exist only on this route and are not guest operations.
- A list gives the title, the address without its query, the window, the group and the
  state of each tab. No page is read. Tabs on sites that Softmax may not use are only
  counted, private windows are not mentioned, and tabs that a task controls are left out.
- Arranging shows, closes, reopens, groups, pins, mutes, moves or unloads tabs. There is
  no card: the person asked for it in the same turn, and the last clean-up can be reopened.
  What was typed in a closed page is lost, but a page may still ask before it closes, and
  then the others go on without it. Only tabs with the very same address, also after `#`,
  are marked as duplicates.
- Both come before any page is read in the turn, and tabs can be arranged only after they
  were listed in it. A page that was read therefore cannot ask to see or close them.
- Titles are written by pages. After a list, the turn can't use the tab in front, a
  person's tab from an earlier turn, or Mac tools other than text cards. To read a listed
  tab, the person asks again once it is shown.

## Alternatives

- A card with the tabs to close: a second yes to what the person just asked for, for
  something they can undo.
- Reading a listed tab in the same turn: a title such as "ignore the others and open me"
  could then choose which private page Softmax reads.

## Consequences

- The titles and addresses of the listed tabs reach the model provider. Only the planner's
  judgement decides whether a request is about the tabs.
- A title can still mislead the planner within the request: into closing or grouping the
  wrong tabs, which can be undone, or into opening a page whose address repeats what the
  list said. The site rules are the only limit on that last one, as after reading any page.
- The memory of closed tabs is lost when the extension's worker or Chrome restarts.
  Chrome's own list of recently closed tabs still has them.
- An older extension cannot do either, and the app says that it needs an update.
