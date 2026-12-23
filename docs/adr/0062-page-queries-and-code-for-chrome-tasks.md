# ADR-0062: Page queries and code for Chrome tasks

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0049 (companion adapters) and ADR-0057 (Chrome tools for the paired router)

## Context

Asked to remove the ads on wikipedia.org, Softmax said there were none. The button that closes
the donation banner was part 373 of 426, and a snapshot returned at most 256. The planner had
no way to look further, to see how a page is built, or to read a list as rows. Work over many
pages cost a model round for each step, and a turn has 24.

ADR-0049 forbids a guest's JavaScript in a page. That stays.

## Decision

- **`browser.query`** takes an XPath 1.0 expression and returns matches, with refs that steps
  can use. `columns` gives one row of fields per match. `depth` outlines what is inside a match,
  and `ref` starts from an element, which gives the DOM axes such as `ancestor::`.
- The browser's own evaluator runs the expression, over an inert copy that fixed extension code
  makes of the page. The copy leaves out scripts, hidden form values, credential and payment
  fields and the query strings of addresses. Leaving them out of the answer would not do: a
  condition such as `[starts-with(@value,'a')]` would still reveal them.
- **`chrome_code`** runs a short script in the planner's process. It is not a wire operation.
  The script can call open, snapshot, query, extract, act and close. Each call becomes the same
  request to the app as the tool of that name, with the same site rules, task tabs, Stop and
  sensitive-step barrier. It cannot reach the operations that show a card, the person's open
  tab, or any other Mac tool. Its output counts as page text, so ADR-0057's limits on the rest
  of the turn apply.
- The engine is [Rhai](https://rhai.rs), a scripting language in safe Rust, with no modules, files,
  network, clock or `eval`. The host limits source size, operations, depth, variables, value sizes,
  time without a call (3 s), calls (80 a turn) and output (12,000 bytes). A stop ends the script
  between two operations, and the script cannot catch it.
- Plain tools stay the default for single steps. Two skills teach when and how to use the others.

## Alternatives

- **XQuery.** Browsers have no XQuery engine. The Chrome Web Store forbids an extension to
  [build an interpreter for commands from a remote source, even as data](https://developer.chrome.com/docs/webstore/program-policies/mv3-requirements).
  XPath is the part of XQuery that browsers have. `columns` and code cover its loops,
  sorting and joins.
- **JavaScript in the page.** It could send requests, submit forms and read secrets, past every
  check in ADR-0049.
- **CSS selectors.** They cannot match text or go up from an element.
- **A JavaScript engine for the code tool.** Models write JavaScript best. QuickJS is C, and
  page text would reach its memory. Boa is Rust, but has no limit on memory and adds 160 crates.
- **[Monty](https://github.com/pydantic/monty), a Python subset.** Models write Python well too, but it is
  young and its authors do not promise that a script cannot abort the process that hosts it. It would
  need a worker process. That is the way forward if models trip over Rhai's syntax.

## Consequences

- A query reads the whole page, up to 20,000 elements, so "not on this page" can be checked.
- XPath cannot be interrupted while it runs. The extension therefore refuses expressions that
  nest searches more than two deep, and on large pages those that search the page again for each
  element. This is a rule about shapes, so a slow expression may still pass and hold up the tab.
- Content in frames from other sites and closed shadow trees stays out of reach.
- The planner gets a new dependency with 10 small crates below it.
- A script can visit more pages in a turn than single calls could. Every visit still passes the
  site rules, and 80 calls is the ceiling.
- An extension from before this change answers that it needs an update.
- No automated test measures how well a model writes these expressions and scripts.
