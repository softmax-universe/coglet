# ADR-0077: A web page with a runtime is part of the cogent's presence

- Status: Proposed
- Date: 2026-12-29
- Supersedes / superseded by: Builds on ADR-0036 (presence) and ADR-0072 (one active face).

## Context

A web page that runs a Softmax runtime is one more place where the person's cogent has
coglets. The Mac router matches presence to the app in front by bundle id, and every site in
a browser has the same one. No extension may be needed to tell them apart.

## Decision

While a page with a runtime of the person is on this Mac's screen, the router adds that site
to presence, and tells the device its origin, name and icon. Presence grants no rights.

### 1. What a page runtime reports

Cogora's `registered` frame says `"features": ["page"]` if it takes this frame. A runtime
sends it only then, after `registered` and on each change:

```json
{"type": "page", "site": "https://example.com", "name": "Example", "icon": "<base64 PNG>",
 "visible": true, "focused": true, "focused_ms": 1200, "browser": "chrome", "platform": "mac"}
```

- `site` is an origin, never a URL. Only the runtime in Softmax Connect's frame reports: that
  is how a site has a runtime. It does so only when an account is signed in there. A runtime that is a tab of its own, or in an extension, sends
  nothing yet. The frame takes the embedding origin from the browser (`MessageEvent.origin` of its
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
a browser is in front on this Mac, and forgets the pages when it ends or is silent for 45
seconds. Nothing is polled.

### 3. Which Mac, without the extension

A page counts only if all of these hold:

- it is visible and focused, `here` is true, its `platform` is `mac`, and its `browser` is the kind that is
  in front here (`chrome` includes the browsers that call themselves Chrome);
- it got the focus no earlier than 3 seconds before that browser came to the front here.
  Switching to the page, or to the browser that shows it, gives it the focus then. A page
  that was left focused on another computer got it before.

If pages of different sites count, or none does, the browser's icon shows.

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

Conversation protocol v7 adds, after `presence_update`, on attach and on change:

```json
{"type": "site_presence", "revision": 7,
 "site": {"origin": "https://example.com", "name": "Example", "icon": "<base64 PNG>"}}
```

Without `site`, no site is in front. `name` and `icon` may be missing. A device shows the
origin's host where it names the site, because `name` can claim anything. Devices below v7
get none of this and `presence_update` is unchanged.

## Compatibility

Older Cogora: no `page` feature and no stream (404), so nothing changes. Older page: it sends
no `page`. Older device: it offers v6 or lower. Each part can ship alone.
