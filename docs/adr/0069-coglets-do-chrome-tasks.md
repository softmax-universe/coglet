# ADR-0069: Coglets do whole tasks in Chrome

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0057 (Chrome tools for the paired router)

## Context

The paired router's planner used Chrome itself. In 33 test tasks with the real extension
it finished about half. It lost track of long tasks, stopped one step early, and could not
send, buy or submit, because ADR-0057 rules that out. On 2026-12-22 David Bloomin chose a
cogent made of coglets that may do those steps, with an approval card for each one.

## Decision

- The app asks for this by offering `browser.task` in its catalog. The router then hides
  the other `browser.*` operations from the planner, gives it the one tool `chrome_task`,
  and runs the task with the coglets in `app_presence/chrome`. Without that name, all
  stays as in ADR-0057. The app offers it while a switch in Settings is on, which it
  is unless the person turns it off. It started off until the coglets matched the planner:
  on 2026-12-23 they passed 45 of the 45 test tasks that both ran, and the planner 44, with
  a median of half a second more for each.
- `graph.json` says which operations each coglet may call and whom it may write to. The
  router enforces both. The coglet that reads many pages can only open, read and close
  tabs. The one that checks the work has no browser. None has the model key.
- The app stays the authority. It checks every operation as before: sites, blocked sites,
  the person's open tab, Stop and the turn.
- `browser.press` is new on this route. It clicks one button and takes no other kind of
  step. The app turns it into a `browser.commit`, so every press shows its own card that
  names the site and the button. After a no, the app refuses it for the rest of the turn.
- A turn has one Chrome task. What a page says could otherwise come back as a second one.
- If a task ends early after a press was sent, the router says that it may have happened.
- Before each press, one coglet compares the filled-in page with the person's own words.
- The coglets' source is `coglets/chrome` in softmax-universe/chromelet, next to the
  extension and the test tasks. The router holds a built copy.

## Alternatives

- More rules for the planner: its instructions were already long, and one model context
  held every page of a task.
- Coglets as separate processes: the router already contains the Wasm engine, and a task
  ends with its turn.

## Consequences

- A mistake can now send something. The card is what stands in the way, so it names what
  is pressed and where, and never covers two presses.
- A task costs more model calls than before, up to several dozen for a long one.
- The planner's scripts (`chrome_code`, ADR-0062) are not available to the coglets. Reading
  many pages at once and reading tables cover part of that.
- The built copy has to be updated by hand when its source changes.
- A new Chrome operation is needed in both places, the planner and the coglets. A test
  fails when the coglets lack one.
