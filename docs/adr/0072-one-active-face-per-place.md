# ADR-0072: One active face in each place

- Status: Accepted
- Date: 2026-12-23
- Amended: 2026-12-23, every face speaks for the person's own cogent
- Amended: 2026-12-26, the person calls for a face, and the best available one comes
- Amendment proposed: 2026-12-30, negotiated connected arbitration with local fallback (not implemented)
- Supersedes / superseded by: Builds on ADR-0036 (presence).

## Context

A person can have several faces of Babybear on one computer: the Softmax app's, the Chrome
extension's, and one that a web page brings, such as Softmax Connect's on
`cogent.softmax.com`. On 2026-12-23 David saw two at once. Both draw a bear in the same corner
and both listen to Option.

David asked for the presence system to allow one active face in each place, "the most
expressive, most capable face available". A place is a device now, and may be a group of
devices or a room later.

The parts so far each solve one piece. ADR-0036 says which coglets the cogent attends to, with
at most `limit` present, and does not rank faces. The app's connection to the extension
already tells the extension to put its bear away. The extension already tells pages of Cogora's
host whether the app runs. Connect's page asked nobody.

## Proposed connected amendment (2026-12-30)

The accepted local behavior below remains the implemented baseline. The proposed
connected rule is specified in [Active-face arbitration v1](../../spec/active-face-arbitration.md).
It replaces the claim that same-computer selection never uses a server, **only
for authenticated participants that negotiate the feature and have a verified
computer binding**. The fixed order remains app > extension > web. Offline,
signed-out, unsupported and unenrolled faces retain the local hierarchy; this
is not a proposal to make the face depend on network access.

Connected selection is keyed by authenticated `(Principal, peer_key)`, never
by network or focus hints. Registration lasts independently of foreground
browsing. Server-issued generations, polling leases and a drain before handoff
fence stale disconnects and reconnects. The linked contract owns the exact
proposed frames, feature negotiation, prior-version behavior and acceptance
matrix. No new fields go in the legacy `register`: older servers reject them.
The feature must be negotiated on each connection before joining.

The browser worker currently registers using only `type`, `compute_mode` and
`namespaces` (`surfaces/browser-runtime/web/js/worker.js`). Its existing
`page-listener-v1` negotiation is separate from arbitration. The Mac's
`crates/coglet-hub/src/app_presence/web.rs` watches pages only while a browser
is in front; its `here` and focus filtering serve page presence, not ownership
or computer enrollment. Neither mechanism is an arbitration identity source.
The Mac needs an app-lifetime registration independent of that page stream.

This amendment defines a contract for review, not runtime implementation or
an assertion of existing server support. Server implementation and its old/new
compatibility tests precede consumer implementation at the independent service
boundary. Each side remains usable without the other. Establishing trusted
computer bindings and kind admission is an explicitly reserved identity/privacy
boundary: without it the server refuses participation, rather than guessing.
No enrollment mechanism, new authority, page collector, credential handling,
conversation sharing or live activation is approved here. The existing sharing
consent requirements below are unchanged.

Local fallback cannot guarantee exclusion between disconnected browser profiles
without a trusted local bridge. The contract states that limitation instead of
claiming partition-proof server selection. Server arbitration is no longer
rejected outright; **server-only arbitration** remains rejected because it
would break offline and signed-out use.

## Decision

The following is the accepted local baseline; the proposed amendment above
qualifies its server-selection statements only when negotiated.

**In each place at most one face is active.** Only the active face is drawn, listens to the
talk key, and speaks. The others are not drawn and leave the key alone.

**The most capable available face is the active one**, in this order:

| Rank | Face | What it can do that the next can't | Available |
|---|---|---|---|
| 1 | Softmax app | the whole computer, and voice in every app | while it runs |
| 2 | Chrome extension | every tab that it may use | while the app is away, where Chrome lets it draw |
| 3 | A web page's own | that page | otherwise |

The order is fixed. Faces don't measure themselves or claim a rank.

**When the active face goes, the next one takes over**, and gives way again when a better one
returns. "Available" means that the face can be there now, not that it is installed.

**Hidden is not unavailable.** A hidden face can still come, so it keeps its rank, and no lesser
one shows in its stead. When the person calls for a face, the best available one comes, also if
they had hidden it. For the extension's bear, these are calls: holding the talk key, a click on the
toolbar icon, and opening `cogent.softmax.com`. A tap of the key is none. Hidden again on that page,
it stays hidden until the next call. Where the extension can't put its bear, that bear is not
available, hidden or not, and the page's own shows. Before this, a hidden bear held its place but
only the toolbar icon called it, which could leave `cogent.softmax.com` with none.

**Each face learns only from the one above it.** The app tells the extension through the native
connection. The extension tells Softmax's own pages with `{running: true | false | null}`
(browser spec). No page can put a person's bear away. Only `cogent.softmax.com` is ever asked
something, namely what it shows and offers while the person talks to the extension's bear there. A page draws nothing until it has an answer, so that no second bear flashes up.

**A place is one computer.** Nothing here needs a server, so the rule also holds offline and
signed out.

**Every face speaks for the person's own cogent.** Which face shows and who answers are two
questions. The answer to the second is always the same: the person's cogent, with one
conversation and one memory. David: "you should always be talking to your cogent, or, if you
don't have a cogent, then a cogent to adopt, and then that cogent should take over whatever
face is available."

- **Whose it is.** Of someone at Softmax, the cogent that Cogora names at
  `GET /v1/connect/cogent`, because someone who also adopted one on the web picks between the two.
  A face asks again after five minutes at most. An older Cogora doesn't know the address, and there
  it is the one at `/user/NAME/cogent`. Of others, the one of their Softmax account, and before that the one their browser visits.
- **Someone who has none** is offered one to adopt, and nobody gets one without asking. Adopting
  must never cut the person off from a cogent they adopted before. Cogora's `/v1/connect/link` keeps
  it: it brings that one along with its memory, and asks somebody who then has two which one it is.
- **The web page and the extension** send what the person says to the cogent, and it answers.
  In front of `cogent.softmax.com`, whose own bear gives way, the extension passes on what the page
  says that it shows and offers, and gives the page the actions from the answer. So the person's
  own cogent can act there, and the page doesn't get the question. The app's bear works such a page
  through its controls.
- **The Softmax app** answers by itself, because it acts on the computer, has to be quick and has
  to work offline. It speaks for the cogent by sharing the conversation: before a turn it gets
  the latest exchanges from the cogent, and after one it tells the cogent what was said
  (`catch_up` in `surfaces/browser-runtime/guests/cogent.rs`). A turn waits for this 1.5 seconds
  at most, counted from when the person asked, and goes on without it.

**The app shares only after the person has turned it on.** What is said there can hold anything
on their Mac. Cogora keeps the conversation, and has no way yet to clear it or let it expire,
while the app's own logs stay on the Mac for 30 days at most. The setting is
`cogent.shareConversation`, off by default. It shares what the person said and the answer, and no
screen facts, pictures or tool results. What looks like a key or password is taken out, as in the
app's own log. The switch is in Settings, under Connections, and the app's own
controls for cogents refuse to turn it. A change restarts the app's router, so it counts
within seconds; an answer that is being sent at that moment can still arrive. Only the app's own
computer conversation is shared, not those of apps with a coglet of their own, such as Minecraft.

**What the app's own log hides is not shared either.** A turn that used the app's tools for calendar
events, a Slack, GitHub or Gmail account, browsing history or cookies stays on the Mac, question
and answer, also when the tool failed. So does a turn that talks about a password, PIN, key or the
like, because people say those in more ways than the app can find and take out. So do the eight
turns after any of these, because the app still remembers the first one then and can repeat it. The
app's own conversation keeps all of them. A request that was stopped, failed or took too long counts
in the same way, because the person may say the rest in the next one.

This is a rule about turns, not about words. What the app repeats even later, or a reminder that the
person made from an event, is shared like anything else. So is what it read on a web page, also when
that page is Gmail or Slack, or what an answer repeats of the text on the screen or selected there,
and a password that nobody called one in that turn or the eight before it. The words for one are
known in the larger languages, not in all that the app can hear. A code or key in other words than
digits is noticed only next to some words for what it opens, and number words count as digits only
in English.

The app takes the token that `cloudflared` keeps for the person. It never opens a sign-in
page for this, keeps the token in memory, and sends it to Cogora alone. What the cogent tells about
another face is conversation, never permission: every step still needs what it needed before.

## Later: groups of devices and rooms

Faces on different devices can't see each other, so the router has to choose. It already knows
which devices' faces are present (`face_presence`). A place would become a named set of
devices, and the router would keep one of their faces in `present` and tell each device with
`presence.changed`. Each device's own active face, chosen as above, would be its one candidate.
So nothing decided here has to change. What is open is how to choose between devices of the same
rank. Baby Bear lets the microphone that heard the person best win, and keeps the winner for
the rest of the conversation, which is a good start.

## Alternatives

- **A marker in the page** that the extension's bear obeys, or that hides the page's bear. Any
  site could set or read it, and so hide the person's bear or learn that they use Softmax.
- **An election between equal faces**, with claims that expire. The three faces have a clear
  order and a direct line to each other, so there is nothing to vote on.
- **Let the cogent on Cogora answer in the app too.** Then one mind would answer everywhere. But it
  has no tools for the computer, each step would take a round trip, and the app would be mute
  offline. It stays the aim once the cogent can hold the app's tools.
- **Keep the app's assistant apart**, as before this. Then the person talks to somebody else as
  soon as the app's bear takes over.
- **Let the page of `cogent.softmax.com` keep its bear next to a better one** (ADR-0074). With the same cogent behind every face, the second bear has nothing to add.
- **Let the router choose on one computer too.** It fails when the computer is offline or signed
  out, and adds a round trip before a bear can show.

## Consequences

- A page in the extension's place, such as Connect's, must ask before it draws. In a browser
  without the extension nobody can tell, so there the page's own face shows, even while the app
  runs.
- A page asks again after Chrome has stopped the extension's idle worker, at the latest after
  30 seconds. If a better face came up in between, two show until then.
- Not covered: the extension in two Chrome profiles or two browsers. The app receives a
  connection from each and keeps the newest, so the other one takes the app to be away and shows
  its bear. That can be fixed in the app's `BrowserBridgeService`. While the app is away, nothing
  sees both profiles, and each has its own bear.
- Until the person turns sharing on, the app's bear is still an assistant of its own, without the
  cogent's memory.
- An exchange that could not be told is tried again after a minute and with the next turn. If the
  app quits before that, it is lost to the cogent. At most eight wait.
- The cogent keeps the app's exchanges like all others. To let them expire, Cogora has to drop
  them from the cogent's state and from the history of its commits.

## Verification

Chromelet's `extension/tests/BrowserBackground.test.js` and `extension/integration/Bear.test.js`:
what a page hears with the app, with the extension's bear, in a frame, and where the extension
can't draw. The browser runtime's tests cover that `<coglet-babybear>` follows the answer.

One cogent: `surfaces/browser-runtime/dev/cogent.test.mjs` for `catch_up` on a real Cogora,
`coglet-hub`'s `app_presence::cogent` for the app's side, and Chromelet's
`extension/tests/Companion.test.js` for someone without a cogent.

## Amendment: apps with a runtime

An app of the person that runs a Coglet runtime on a Mac is a face there too. It reaches the
Softmax app only through Cogora: there is no socket between the two and no registration with
the app. Cogora's `docs/runtime-app-presence.md` defines what such a runtime claims
(`app_claim`) and the stream of the person's apps, `GET /v1/runtimes/apps`.

### Computer id

Programs of one person on one Mac share an id in
`~/Library/Application Support/Softmax/computer-id`: 1 to 128 ASCII letters, digits, `.`,
`-` or `_`. The first that needs it makes it, at random. It is not secret, not a hardware id
and grants nothing.

### Messages

1. A face asks the Cogent `{"app_ask": {"path": RUNTIME, "text": TEXT, "voice": BOOL},
   "number": N}` as `cogent.ask`.
2. The Cogent sends `{"app_ask": {"id": I, ..}}` as `app.ask` to `RUNTIME/babybear`.
3. That face renders it for its page, with the sender as `from`, and a page answers only its own
   Cogent. The page submits `{"app_answer": {"id": I, "say": TEXT}}`.
4. The face sends `{"app_answer": ..}` as `app.answer` to whoever asked it.
5. The Cogent takes only the answer with an open id, from the path it asked, once, and tells
   the asking face `{"say": TEXT, "number": N}` or `{"trouble": WHY, "number": N}`.

Without `text` this is a probe, answered with `{"app": "ready", "number": N}`. Cogora's ACLs
and route targets decide every send, as before. Nothing is granted by a claim. An answer is
words only: the asking side carries out nothing from it, and what the app does itself stays
behind the app's own permission checks.

### What the Mac does

The hub listens only while the person shares the conversation. It shows an app, with its name
and its icon on this Mac, only while all of this holds: the app is in front, Cogora lists
exactly one runtime with its bundle id and this computer's id, and that runtime answered a
probe. Then a question without a picture goes to the app, and its answer is spoken by the
Softmax app. Otherwise Babybear shows computer use and answers itself: with sharing off,
when signed out or Cogora is unreachable, with several windows of the app, and for an app
that is a local companion. An app that fails to answer is probed again before it is shown.

Presence stays in memory. It is in no log or stored history.

### Rolling it out

Nothing shows until the stored Cogent and face in Cogora run the guests with these messages,
the app packages the same face, and its page answers `app_ask`. The Cogent's route targets
have to cover the person's runtimes.
A runtime runs only the face that it packages, so an app has to package the new face no later
than Cogora stores it.
