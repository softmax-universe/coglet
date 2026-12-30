# The coglets that do Chrome tasks

`coglets.wasm` holds their program and `graph.json` says which ones there are, what each
may do and whom it may write to. Both are copies. The source is `coglets/chrome` in
softmax-universe/chromelet.

Only builds with the feature `chrome-coglets` include them. They work when the app offers
`browser.task`; without it the planner uses its own Chrome tools.

## Web search

The coglets can check a fact with the app's `web.search`. They get it only if the app offers
it and the host supplies a turn's `public_search_queries`: up to four queries that it
established, apart from any model, page or private context, to hold public facts only. They
also get the person's own words, and send only listed queries made of those words. Nothing
supplies the list yet, so search is off. `../chrome.rs` translates between the coglets'
request and answer and the app's.

## Copies from chromelet

These two files, the skill pack, the shared tool wording in
`coglet-llm/src/computer/browser/shared/` and the Mac app's browser extension fixtures come
from chromelet. `scripts/chromelet.lock.json` records the commit and each file. Never edit
them here.

- `python3 scripts/chromelet.py check` fails when a file differs from the record. Every pull
  request runs it.
- `python3 scripts/chromelet.py status ../chromelet` compares them with a chromelet checkout,
  and also fails when the record is behind its HEAD.
- `python3 scripts/chromelet.py sync ../chromelet` updates them.
- The `chromelet refresh` workflow syncs from chromelet's main every hour and opens a pull
  request. It needs the two secrets named at its top and does nothing without them.
