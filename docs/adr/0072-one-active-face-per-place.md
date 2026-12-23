# ADR-0072: One active face in each place

- Status: Accepted
- Date: 2026-12-23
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

## Decision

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
returns. "Available" means that the face can be there now, not that it is installed. If the
person hides a face, it still holds its place, because they asked for no bear and not for
another one.

**Each face learns only from the one above it.** The app tells the extension through the native
connection. The extension tells Softmax's own pages with `{running: true | false | null}`
(browser spec). A page never tells the extension anything, so no site can put a person's bear
away. A page draws nothing until it has an answer, so that no second bear flashes up.

**A place is one computer.** Nothing here needs a server, so the rule also holds offline and
signed out.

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

## Verification

Chromelet's `extension/tests/BrowserBackground.test.js` and `extension/integration/Bear.test.js`:
what a page hears with the app, with the extension's bear, in a frame, and where the extension
can't draw. The browser runtime's tests cover that `<coglet-babybear>` follows the answer.
