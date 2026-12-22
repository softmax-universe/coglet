# ADR-0057: Chrome tools for the paired router

- Status: Accepted
- Date: 2026-12-22
- Authors: Softmax Mac
- Supersedes / superseded by: Supplements ADR-0049 (browser bridge)

## Context

While the Mac app is paired with its own local router, it stops its local
runtime. The browser bridge was reachable only from that runtime, so a paired
person could connect Chrome and still have nothing that could use it.

## Decision

- The app adds `browser.open`, `snapshot`, `extract`, `batch`, `keep` and
  `close` to the Computer domain it registers with the local router. There is no
  second domain, because Chrome in front would then hide the other Mac tools.
- `BrowserBridgeAdapter` stays the only path to Chrome. The site list, the tabs
  a task may touch and Stop are enforced there, in the app. The router can ask
  and be refused.
- A conversation turn is one browser task. A call must carry the id of the
  app's current turn. The task ends when the turn does; Stop, a disconnect or a
  timeout ends browsing for the rest of that turn.
- `browser.commit` is not offered. On this route Softmax cannot send, buy,
  submit or delete. It leaves the page ready and names the button to press.
- After a page has been read, the planner may use only browser tools and text
  cards for the rest of the turn, so page text cannot steer files, screens or
  plugins.
- A turn that says "Chrome" or "browser" goes to the Computer domain even when
  another app, such as Minecraft, is in front.
- The planner lists the browser skills in its prompt and answers `read_skill`
  itself, from a copy of the pack built in softmax-universe/chromelet
  (`skills/browser/`). Chromelet is the only source. Skills are text and grant
  nothing, so they stay readable after a page has been read. A turn may read six
  without using up its other limits.

## Consequences

- Text from pages on allowed sites reaches the router process on the same Mac,
  and the model provider that already plans Computer turns. It goes nowhere
  else. The app answers these calls only for the router it manages itself.
- The site list starts empty, so the first request for a site is answered with
  how to allow it in Settings.
- A follow-up turn cannot act in tabs from an earlier one, and no turn can act
  in a tab the person opened.
- A turn that uses Chrome may make 32 tool calls. Other turns keep their earlier
  round and call limits. The time limit for every Computer turn is now five
  minutes, up from two, because the router can't know in advance which it is.
- The planner's own answer about a page stays in the conversation history, and the
  next turn has the other Mac tools again. A page that steers that answer could
  still influence a later turn.
