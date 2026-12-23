# ADR-0057: Chrome tools for the paired router

- Status: Accepted
- Date: 2026-12-22
- Authors: Softmax Mac
- Supersedes / superseded by: Supplements ADR-0049 (browser bridge). ADR-0061 adds tabs that are already open; ADR-0073 adds scripts that the person approves one by one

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
  timeout ends browsing for the rest of that turn. After the person's Stop, a
  second click on the toolbar icon sends their request again as a new turn.
- `browser.commit` is not offered. On this route Softmax cannot send, buy or
  submit, or delete anything on a page. It leaves the page ready and names the
  button to press.
- The app also adds `browser.downloads`, `bookmarks`, `history` and `cookies`,
  and three names that exist only on this route: `browser.start_download`,
  `browser.add_bookmark` and `browser.delete_cookies`. The app turns each of the
  three into a `browser.commit` with one fixed kind of step. The router never
  sends a step, so it cannot ask for a submit, an upload or a dialog.
- Approval stays as the [browser capability](../../spec/capabilities/browser-mcp-macos.md)
  sets it, and stays in the app. The three show a card every time. History and
  cookies each show one card per task, which here is one turn, and another only if
  the person allows a further site during it. Bookmarks, history
  and cookies stay off until the person turns them on in the extension.
- After the person says no, or does not answer, the app refuses that operation
  for the rest of the turn without another card.
- The router waits up to four minutes for a card, and always keeps 50 seconds of
  the turn for its answer. It shows no card with under 30 seconds to answer it.
  After a browser call goes unanswered, it sends no more calls in that turn. An
  open card closes when the turn ends.
- After a page has been read, the planner may use only browser tools and text
  cards for the rest of the turn, so page text cannot steer files, screens or
  plugins.
- A turn that says "Chrome" or "browser" goes to the Computer domain even when
  another app, such as Minecraft, is in front.
- The planner loads the browser skills into the skill library (`coglet-skills`),
  lists in its prompt at most nine that fit the request and six general ones, and
  answers `read_skill` and `find_skill` itself. The library is searched in
  English. The pack is a copy of the one built in softmax-universe/chromelet
  (`skills/browser/`), which is the only source. Skills are text and grant
  nothing, so they stay readable after a page has been read. A turn may read or
  search six times without using up its other limits.

## Consequences

- History, bookmark, download and cookie lists hold text that sites wrote, so
  reading one limits the rest of the turn as reading a page does. Like page
  text, they reach the model provider. Cookie values never leave Chrome.
- A page that misleads the planner could make it put what it read, including
  approved history, into an address on another allowed site. The sites the person
  allows are the limit, as for page text. ADR-0060 widens it to every site allowed in
  Chrome by default.
- Text from pages on allowed sites reaches the router process on the same Mac,
  and the model provider that already plans Computer turns. It goes nowhere
  else. The app answers these calls only for the router it manages itself.
- A request for a site that is not allowed is answered with how to allow it. Since
  ADR-0060 that is in Chrome, unless the person chose to list sites in Settings.
- A turn acts only in tabs it opened, unless it asks for one that is already open
  (ADR-0061).
- A turn that uses Chrome may make 32 tool calls. Other turns keep their earlier
  round and call limits. The time limit for every Computer turn is now five
  minutes, up from two, because the router can't know in advance which it is.
- The planner's own answer about a page stays in the conversation history, and the
  next turn has the other Mac tools again. A page that steers that answer could
  still influence a later turn.
