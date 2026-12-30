# ADR-0079: A web page with a runtime is part of the cogent's presence

- Status: Accepted for live-listener-only reporting; no saved visit history
- Date: 2026-12-29
- Supersedes / superseded by: Builds on ADR-0036 (presence) and ADR-0072 (one active face).

Owner decision, 2026-12-29, relayed in the task's recorded owner decision on the
recommendation “Approve, with the changes”: “Yes do whatever you think should be done here”.
Acceptance is limited to the revised scope below: reporting only while the person's own
Mac app listens, with no saved visit history. It does not authorize the earlier automatic
reporting on feature advertisement.

## Browser-local publication, private reporting intervals

Connect publishes only its current site display facts to the Cogora-origin frame
on frame load, focus/blur, visibility, pageshow and head metadata changes. It reads
and rasterizes the icon on that same schedule. There is no `page?` request and
no listener-dependent message to the parent, icon request or DOM mutation. The
frame installs its receiver before asynchronous account initialization, so an early
publication or interval does not require a parent-visible retry.

This replaces the previous hold, including its objection to unconditional metadata
collection: **browser-local collection is unconditional; disclosure to Cogora is
not**. The interpretation here is that the listener-only approval limits telling
Cogora, not moving current facts within the browser. This is a design interpretation,
not an additional quote or recorded decision from the owner; privacy review must
assess it before merge. It deliberately collects a bounded current name, origin,
icon and focus state locally even when nobody listens. No URL, title or content is
collected by this path. A separate explicitly requested look remains unchanged.

The frame retains one latest record in memory, never a visit history. An account-owned Connect frame enables its collector. Own-origin top-level HTTP(S)
pages that import the runtime also enable the same collector, readiness and private
interval path; their site is their own `location.origin`. Extension pages remain
excluded. Enabling is only readiness, not permission to disclose: the Worker and
server still require an account-owned runtime and a live same-person listener. The Worker announces readiness
only after that collector enables and the server advertises `page-listener-v1`.
Only a live server-authorized interval permits a report across the worker's network
connection. Stop, disconnect, sign-out and restart clear the interval and forget
reported facts; current browser-local facts remain replaceable in memory, not a
report cache or a backlog. A later interval reports those current facts with the
original focus-transition time, never a new focus age. Icon callbacks are fenced
against newer local publications and read no private interval. Late worker replies
are checked against the current connection and interval. No listener means no
metadata leaves the frame, even if the browser-local icon read completes later.

`dev/page.test.mjs` covers local publication traces, early enable, stop, focus age,
readiness negotiation and stale intervals. `dev/page-browser.test.mjs` embeds the
real Connect script in Chromium and checks identical parent-visible messages and
icon requests with and without listening, plus no forwarding while stopped.

## Context

A web page that runs a Softmax runtime is one more place where the person's cogent has
coglets. The Mac router matches presence to the app in front by bundle id, and every site in
a browser has the same one. No extension may be needed to tell them apart.

## Decision

While a page with a runtime of the person is on this Mac's screen, the router adds that site
to presence, and tells the device its origin, name and icon. Presence grants no rights.

### 1. What a page runtime reports

Cogora's `registered` frame advertises `"features": ["page-listener-v1"]` only if it
implements the entire listener lifecycle below. Advertisement alone never permits reports.
The new runtime sends `{"type":"page_reporting_ready"}` once after that registration;
only these ready runtimes receive commands. An older page therefore receives no unknown
frame, and an older server (including one advertising only `page`) receives no new frame.

Only while a live authenticated `/v1/runtimes/pages` listener of exactly the same person
exists does Cogora send `{"type":"page_reporting","session":"<opaque interval>"}` to
ready account-owned Connect runtimes. Visitors, signed-out and other people's runtimes
are excluded. The interval is fresh on every start and runtime reconnect, bounded to 128
characters, and bound to that runtime connection and listener interval. It grants no rights.
Connect then reports its latest browser-local facts, with their original focus age:

```json
{"type": "page", "session": "<opaque interval>", "site": "https://example.com",
 "name": "Example", "icon": "<base64 PNG>", "visible": true, "focused": true,
 "focused_ms": 1200, "browser": "chrome", "platform": "mac"}
```

Cogora accepts reports only on that ready runtime connection, for its current interval,
while a same-person listener still exists. On last listener loss it invalidates the interval,
forgets all reports, and sends `{"type":"page_reporting"}` (no session). A late report is
ignored, not stored. Disconnect, sign-out and reconnect also invalidate and forget. Connect
stops reports on stop/disconnect and fences late worker replies with the interval.
Browser-local publications continue independently of that interval. The embedding script keeps only its current focus-transition
timestamp locally, including without a listener, so a start cannot renew focus age; this
is not a visit history and is never sent without an authorized interval. No listener means no reports, even with the feature enabled. A new listener
gets an empty list until fresh reports arrive. Multiple listeners do not create histories.
The server must bound and rate-limit reports and retain them **only in memory**: never in
logs, durable members, grants, receipts, audit or outbox (nor as hashes of sites). A server
without this lifecycle must not advertise `page-listener-v1`.

- `site` is an origin, never a URL. A runtime in Softmax Connect's frame reports the embedding site;
  an own-origin top-level web runtime reports its own origin through that same
  collector. Both disclose only when an account is signed in and its listener is
  present. An extension runtime sends nothing. The frame takes the embedding origin from the browser (`MessageEvent.origin` of its
  parent), not from what the parent writes in a message. Cogora admits such a runtime only
  from its own pages (the `Origin` check), so a site cannot name another one.
- `visible` is true only if the frame's own document is visible too, which the browser
  decides. `focused` is the site's word: a site that lies can show its own icon while the
  person is on another page, and gains nothing else.
- `name` (`og:site_name` or `application-name`, never the title) and `icon` are the site's
  own claims. The page draws its icon to a PNG of at most 64 pixels. The router takes a PNG
  of at most 8 KiB and 128 pixels and nothing else. No address of an icon is passed on, so
  the device fetches nothing.
- `focused` is the focus of the page around the frame, which the script in that page tells
  the frame. `focused_ms` is how long ago it got the focus. Reconnecting does not renew it.

### 2. How changes reach the router

Cogora serves `GET /v1/runtimes/pages` to a member: an event stream whose every `data:` line
is `{"pages": [...]}`, all connected runtimes of exactly the caller (also for an
administrator) that sent `page`, each with the fields above and `focused_ms` as of the time
of sending, and `here`: whether the runtime connects from the same network address as this
request. No address is passed on. One comes at once and one on every change: a page opened, focused, hidden or
gone. A comment line comes at least every 15 seconds. The router holds the stream only while
the Mac app is attached and a fresh foreground observation says a browser is in front, and forgets the pages when it ends or is silent for 45
seconds. Nothing is polled. Detach clears foreground, pages and browsing, closes the stream,
cancels reconnect, and fences late events. Reattach requires a fresh foreground observation.
A change of foreground browser also starts a new observation interval. Stream loss clears
the display before any retry. Cogora must end reports when this last listener disconnects;
feature advertisement is never sufficient. Server request/access logs must exclude page
report bodies and site metadata; disconnect cleanup must not write a visit record.

### 3. Which Mac, without the extension

A page counts only if all of these hold:

- it is visible and focused, `here` is true, its `platform` is `mac`, and its `browser` is the kind that is
  in front here (`chrome` includes the browsers that call themselves Chrome);
- it got the focus no earlier than 3 seconds before that browser came to the front here.
  Switching to the page, or to the browser that shows it, gives it the focus then. A page
  that was left focused on another computer got it before.

If pages of different sites count, or none does, the browser's icon shows.

This is a display guess only, never routing, authorization, permissions or evidence of
which device owns a runtime. The router never creates a durable `web:<origin>` member:
site data and its hash bypass `transition()`, `presence_upsert_member`, and every durable
presence mechanism. The native domain's routing and durable snapshot stay unchanged.
Only the ephemeral `site_presence` display frame carries the current site.

This is inference, not proof. A page that gets the focus on another Mac of the same network,
while the same kind of browser is in front here, counts until this Mac's browser comes to the front again. It
also errs the other way: after a restart of the router, or if the page and the router reach
Cogora over different addresses (IPv4 and IPv6), the site does not show. A later signal
from the extension would be one more input to this rule, not a second path.

### 4. Whose runtime

The stream lists only runtimes of the member whose token asks. A Connect session of a
softmax.com account is that member's once the account is linked (`/v1/connect/link`). Before
that, and for visitors, the runtime belongs to a `web:` principal and is not listed. A page
whose person signs out loses its runtime.

### 5. Settings

The router asks only if `app_presence.web_presence` is set (`cloudflared`, `url`). It does
not depend on `cogent`, which is set only when the person shares the conversation, and
nothing here shares it. The router sends Cogora the person's token and no fact about the Mac;
Cogora can see when a browser is in front, from when the stream is open.

### 6. What the device gets

Conversation protocol v8 adds, after `presence_update`, on attach and on change:

```json
{"type": "site_presence", "revision": 7,
 "site": {"origin": "https://example.com", "name": "Example", "icon": "<base64 PNG>"}}
```

Without `site`, no site is in front. `name` and `icon` may be missing. A device shows the
origin's host where it names the site, because `name` can claim anything. Devices below v8
get none of this and `presence_update` is unchanged.

## Compatibility

Older Cogora: no `page-listener-v1` feature and no stream (404), so nothing changes. Older page: it sends
no `page`. Older device: it offers v6 or lower. Each part can ship alone.
