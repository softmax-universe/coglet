# Browser runtime

A Coglet runtime that runs in a web page. A page on Cogora's host includes one
script:

```html
<script type="module" src="/runtime/js/coglet-runtime.js"></script>
```

The script starts a Worker, which registers itself with
[Cogora](https://github.com/softmax-universe/cogora) as a runtime of the
signed-in user. The user can then launch coglets stored in Cogora on that tab,
and they run in the tab. It is experimental: tested in Chromium, the playground also in
Firefox and WebKit, and nothing is kept when the connection ends.

## How it connects

1. The Worker opens a WebSocket to `/v1/runtimes/ws` and sends `register`. The
   tab gets a path, `/user/<handle>/runtimes/<name>`.
2. `POST /v1/runtimes/{id}/coglets` sends it the code of a stored coglet, which
   then runs here as `/user/<handle>/runtimes/<name>/<coglet>`. It may send
   only to the `route_targets` in that request.
3. After every step the Worker reports what the coglet asked for. Cogora carries
   out `router.send`, so coglets in several tabs, and those that Cogora runs
   itself, reach each other by path.

While the core is loading, the Worker retains at most 128 page messages and 1 MiB
of conservatively accounted payload (strings, keys and value slots). It refuses
whole messages over either limit, with an error reply for commands and a `refused`
status for other messages; admitted commands run once in FIFO order after startup.
Only JSON-shaped payloads can wait in this buffer. Failed or signed-out startup
clears it and answers queued and later commands with an error until reconnect.
These startup limits do not change commands after the core is ready.

The scope is the connection. Journals are in memory, and when the tab closes or
the connection drops, the runtime and its coglets are gone. A tab that connects
again registers as a new, empty runtime.

A journal keeps every step, so a coglet goes on in a new one after 32 steps, or
once its file has grown by 8 MB, and the old one is deleted
(`RuntimeService::checkpoint`). Files, timers, queued events and open actions
carry over, and `status` counts on. But:

- the `trace` command covers only the current journal
- the guest's step number starts from zero again, and its seed changes, so that
  the ids that it derives from both stay new. A guest that fails a step whose number is not
  higher than the last one, as `coglets/face` does, ends at its first step in the new journal
- a second answer to an action that already has one is refused
- only with `forget_read_answers` in the manifest, inbox rows that were read and the ids of
  finished effects are dropped. Without it, both grow for as long as the coglet runs

## In a Chrome extension

A page of the Softmax extension can be a runtime too, also a hidden (offscreen) one. Cogora
admits extensions by id (`--runtime-extensions`, by default only the Softmax extension).
The extension needs:

- the files of `build/web` in its package, the coglets that it runs, and in its page:

  ```html
  <meta name="cogora" content="https://cogora.nexus.softmax.com">
  <meta name="coglets" content="babybear.wasm">
  <script type="module" src="runtime/js/coglet-runtime.js"></script>
  ```

- the host permission `https://cogora.nexus.softmax.com/*`. Without it Chrome leaves
  the person's sign-in out of the requests.
- `'wasm-unsafe-eval'` in `script-src` of its `content_security_policy`.

The public host of Softmax Connect admits it as well. There `POST /v1/connect` makes the
person's Cogent first, and the page then calls `reconnect()`.

**Only packaged code runs.** The Chrome Web Store
[does not let](https://developer.chrome.com/docs/webstore/program-policies/mv3-requirements)
an extension run code that it loads from a server. So a page that names a Cogora elsewhere
runs only the coglets of its own package that `coglets` lists, separated by spaces. The core
compares the bytes of each launch with those, before anything is compiled. It refuses any
other with `not_packaged:` and its hash, and Cogora answers the launch with the code
`not_packaged`. The manifest and the other files of a coglet still come from Cogora, as data.

`build.sh` gives the same bytes wherever the repository is (compared on Linux only), so the extension can take its copy from
the commit whose coglets Cogora has. To change one, ship the extension with the old and the
new build, and store the new one in Cogora once that is out.

**Babybear** is `POST /v1/runtimes/{id}/face`, with the id from the event `connected`. It
runs the one that Cogora stores for everybody, and it reaches only the person's own Cogent.

**When a connection ends**, `watch` gets `disconnected` with a `reason`, and every coglet and
open question of that connection is gone:

- `lost`: the network, or Cogora restarted. The runtime connects again by itself and says
  `connected`; then launch again.
- `signed-out`: the sign-in is over. `signed-out` follows, and nothing more happens until
  `reconnect()`.

This is noticed with the next request, which is at most about 15 seconds later, and after 45
seconds if the network is silent. `terminated` and `fault` end an open question too. A page on
Cogora's own host learns only `lost`, because a WebSocket does not say more.

It connects over a stream instead of a WebSocket (`web/js/link.js`), because Chrome leaves
the sign-in out of an extension's WebSockets. Babybear cannot tell there whether the app
runs or another page shows it.

## What runs where

| Part | Role |
| --- | --- |
| `core/` | `coglet-runtime` built for `wasm32-wasip1`: admission, steps, journal, effects |
| `core/src/engine.rs`, `web/js/engine.js` | `coglet_engine::Engine` on the browser's WebAssembly engine |
| `core/src/graph.rs`, `web/js/graph.js` | Runs a graph of coglets in the page without Cogora (below) |
| `core/src/meter.rs` | Adds deterministic fuel to a guest, because browsers offer none |
| `core/src/page.catalog.json` | What a coglet may do with the page |
| `web/js/wasi.js` | The core's files, in memory |
| `web/js/worker.js` | Hosts coglets and holds the connection to Cogora |
| `web/js/link.js` | The two ways to connect to Cogora |
| `web/js/coglet-runtime.js` | The include: starts the Worker and adapts the page |
| `web/index.html` | Demo page |
| `web/try.html` | Babybear in front of any cogent, to try it |
| `pages/home.html` | A copy of Softmax's home page. `dev/pages.mjs` makes `test.html` and `home.html` from it, each with a bear in the corner |
| `pages/playground.html`, `web/js/playground.js`, `web/js/playground/` | The playground, where a visitor plays with a Cogent and adopts it. `dev/pages.mjs` makes `cogent.html` from it. Its tabs are at `/`, `/avatar`, `/settings`, `/diary` and `/activity`, so the server has to answer each of these with it |
| `web/js/adopt.js` | Adopting: the way through softmax.com |
| `web/js/babybear.js`, `web/js/babybear/` | Babybear's face, voice and text field, as the element `<coglet-babybear>` |
| `web/js/connect.js`, `web/connect.html` | Softmax Connect: a Cogent on any site |
| `web/js/look.js` | A bounded, read-only look at a page, for `<coglet-babybear look>` and `data-look` |
| `web/js/softmax-app.js` | Asks the Softmax extension whether the Mac app runs |
| `guests/` | Demo and hostile coglets |
| `dev/` | Runs a local Cogora, and the browser test |

Each guest is its own WebAssembly instance with its own memory. It reaches the
page only through elements that the page marked: `data-coglet-click` and
`data-coglet-submit` send events, and `data-coglet-output` accepts text. The one other way
is an adapter that the page itself registers.

## A site that coglets can use

A top-level page of Cogora's own origin can call `registerPageAdapter({ describe, act })` from
`coglet-runtime.js`. `page.describe` then returns `describe()`'s `{ text }`, cut to 12 KiB, and
`page.act` gives `act()` a `{ payload_json }` and returns its `{ payload_json }`, each at most
16 KiB. A hidden page does not act. Framed pages and extension copies cannot register.

`guests/page_bridge.rs` (`page` in `guests/manifests.json`) passes these on without a model. It
takes a `router.message` with `{"op": "describe"}` or `{"op": "act", "payload_json": ...}` and
sends the sender a `page.reply` with `{"status", "result"}` or `{"status", "error"}`.

The playground registers an adapter, whose `payload_json` is `{"lines": [...]}` (at most 40
actions) and answers `{"did", "missed"}`. For an account it also asks
`POST /v1/runtimes/{id}/page` to run that coglet. It does so, and says whether it shows
(`{"type": "page_visibility", "visible"}`), only if Cogora's `registered` lists the feature
`page-adapter-v1`. A Cogora without it sees no change.

## A graph without Cogora

`web/js/graph.js` runs a fixed set of coglets that work together, such as the five that
do tasks in Chrome. It is `crates/coglet-graph`, the host that the Softmax app has too, so
limits and message rules are the same. Cogora takes no part: the page brings the Wasm,
which an extension in the Web Store has to have in its package, and answers what the
coglets ask for. Each graph has its own Worker, handles one message, and leaves nothing
behind. It needs `core.wasm`, `core.js`, `engine.js`, `wasi.js`, `graph.js` and
`graph-worker.js`.

## Babybear

A page shows Babybear with one more script and an element that names a stored
coglet of the signed-in user:

```html
<coglet-babybear coglet="demo/babybear"></coglet-babybear>
<script type="module" src="/runtime/js/babybear.js"></script>
```

A page that draws a face can also let Cogora choose between faces
([active-face arbitration](../../spec/active-face-arbitration.md)), with `joinFace("web")` or
`joinFace("extension")` and `watchFace(listener)` of `web/js/coglet-runtime.js`. Without that
call nothing joins. The element in a tab and `web/connect.html` join as `web`. Where Cogora does
not arbitrate, or refuses the join (as it does while no computer is enrolled), only the order
below counts.
After `leaveFace()`, joining renews the connection to obtain a fresh generation;
it never sends a second join on the old connection. A refusal keeps the local fallback.

Babybear shows in one place at a time, the first of these that there is:

1. the Softmax app for Mac, while it runs on this computer
2. the small window that the Softmax extension opens, with `web/babybear.html`
3. the tabs with the element

Everywhere else the element is hidden and its coglet is stopped.

- **The coglet** is `guests/babybear.rs`. A click on the bear opens a field. The
  coglet keeps the conversation, has a model answer through Cogora's `chat`
  adapter, and tells the page what to show with `page.render` on the target
  `babybear`. Another coglet can send it a line with the name of an expression.
  The conversation ends with the tab.
- **The same as in the app**: the prompt, the model, and the last eight exchanges
  as context. The app's own assistant is part of the app and not a coglet, so
  this one is written for the tab. It has none of the app's tools: it cannot see
  the screen, open apps or control Chrome.
- **Voice**: hold Option (Alt) anywhere on the page, talk once the
  bear listens, and let go. The
  microphone button does the same until a pause. Submitting, talking and Escape
  interrupt an answer. The app's own key, the right Option, reaches the page too, so
  while the app runs use the left one.
- **Its voice** comes from Cogora, if the user's own Cogent is bound to a chat adapter
  registered with `--speaks`. Then the bubble shows the answer while the model writes it, and
  each sentence is said as soon as it is there (`web/js/babybear/aloud.js`). What the coglet
  renders at the end is what counts, and only then the page's actions happen. It is not the
  app's voice, which OpenRouter does not have. The browser's own voice is never used.
- **Without its voice** the bear's mouth is zipped, a line says that voice is not available
  and that one can type, and the answers show as text. The zip goes once Cogora says that it
  speaks. The page asks when its coglet starts and when an answer begins, and the answer's
  sound waits up to two seconds for that, the text never. After a check without an answer it
  asks again when somebody uses the page or the network comes back, at first after two
  seconds and then less often, and after a "no" at first after half a minute. An idle page
  does not ask. Somebody who turned the sound off sees no zip.
- **If sound is late or breaks off**, the page asks once more for that piece. If it fails
  again, or Cogora refuses, the sound stops and the voice rests, five seconds at first and two
  minutes at most. If the browser does not allow sound yet, the line asks for a click and the
  mouth stays as it is. The console says why the voice is off, without any words.
- **If the connection breaks** while an answer is awaited, the next one asks the question
  again. A question without any answer for a minute ends with a line that says so. The page
  looks whether Cogora still knows it when somebody asks something or comes back to the tab,
  because a computer that slept does not notice that its connection is gone.
- **What it heard** shows above the bear while you talk. If nothing came of it, the
  bear says why.
- **Where the sound goes**: to Cogora while you talk, if the user's own Cogent
  (`<home>/cogent`) is bound to a chat adapter registered with `--hears`. That adapter has
  OpenRouter turn it into text, which is there about when you let go of the key. Cogora
  stores neither the sound nor the text of it. The page keeps the sound until the text is
  there, and sends it again, twice at most, if something breaks. While somebody uses the page
  it tells Cogora every ten minutes, without any sound, so that a connection is ready. Where the microphone is
  already allowed it opens a tenth of a second after Option goes down, or a quarter while
  Babybear listens or answers. The first quarter stays in the page, in case it was a slip.
- **Without that**, or for two minutes once it failed, there is no microphone button, and the
  line says that voice input is not available. The browser's own speech recognition is never
  used, neither on the computer nor off it. With the attribute `on-device` the sound never leaves
  the computer, so such a bear does not listen.
- **The face** is the app's 3D bear, drawn with WebGL (`web/js/babybear/clay.js`), or
  its flat bear in a browser without a graphics processor. `build.sh` copies the
  expressions from `apps/softmax-mac`. The app's props and scenes are not here.
- **In the corner**: with the attribute `floating` the bear is at the bottom right of
  the window with nothing around it, as the app shows it on the screen.
- **Whether the app runs** comes from the
  [Softmax extension](https://github.com/softmax-universe/chromelet), which
  answers only pages of Cogora's host. The bear goes away up to a minute after
  the app starts, and comes back at once when the app quits. Without the
  extension nobody can tell, so the bear shows.

- **With a cogent**: the attribute `cogent="PATH"` has a coglet that Cogora runs
  answer, `guests/cogent.rs`, as `guests/cogent.md` tells it to. It keeps one conversation with its owner, across tabs
  and after they close. `guests/cogent.rs` says what the two exchange, so any coglet
  that speaks the same can be the cogent.
  From the Softmax extension it can hand over whole tasks in Chrome, as
  `guests/cogent_chrome.md` tells it to. `guests/babybear.rs` passes those on: the
  question comes with `chrome`, the page gets `{"chrome_task": {"id", "task"}}`, and submits
  `chrome_task_result` when it is over. One submit takes 16,000 bytes of JSON, so cut the
  answer to that; a longer one is only `refused`. A new submit replaces a question that is
  still open, so send the result once there is none.
- **Pictures**: a PNG, JPEG, WebP or GIF pasted into the field shows there as a thumbnail
  with a remove button, and goes with the next question, with words or without. The page draws
  it again as a smaller JPEG, which drops its metadata. Only a cogent looks at it, with
  `chat.step`, so its adapter is registered with `--steps` and its model has to take pictures.
  A visitor's cogent has no `chat.step` and says that it did not see it, and so does the page
  if the stored coglets are older. To update those, store Babybear and the cogent again.
- **For a Primer**, the book at `daveey-dev/primer`, the same cogent also keeps what its reader
  did and its own notes, and writes changes to the book, when the Primer's server asks it.
  `guests/primer/mod.rs` lists the messages. It then uses `chat.step`, with an adapter
  registered with `--steps`. A cogent without a Primer has nothing of this.
  Optional mounted form-details stores and the bounded Chrome facts/continuation
  interface are described in [form-details.md](guests/form-details.md). Leave this
  unconfigured until the matching browser interface is available.

  It can give work to other coglets that its owner names, its helpers, and tell what they
  answer, also later: see [helpers.md](guests/helpers.md).

  `guests/cogent.sites.json` lists the sites whose messages the cogent takes. Cogora is to refuse
  the others, and a site still needs the key that Cogora gives it when the owner signs in there.
  `vulcan.ask` accepts only `ask` (the usual turn, including page descriptions) and an unsigned
  `number`, and answers with `cogent.answer` and that number. Other top-level operations are
  ignored, as are Chrome and helper controls inside `ask`. It is not an owner face: it cannot
  keep or recall a place, catch up app history, return Chrome task results, start helpers or
  Chrome tasks, or receive queued helper news. Its model request has no owner conversation,
  Primer notes, or app-context hint, and its exchanges are not added to the owner's history.
  Each site question stands alone; page action lines still work.

  Updating the source alone does not refresh stored templates. After building with `build.sh`,
  an authorized operator must store the adopted Connect template again with
  `node dev/store.mjs connect PATH --only adopted` using their existing adapter bindings and
  credentials. The store command checks the bindings and limits first and prints the prior
  revision for rollback. Existing cogents must follow the refreshed revision (or be updated
  separately if pinned); both the Wasm and `/code/sites.json` must be refreshed. No live
  template refresh is part of a source change.

  Its name, look and voice are data of its own (`do: "look"`), which `recall` gives to any face.
  Of the events it keeps the latest 2 MB, packed: Cogora holds all files of a coglet in memory.
- **To try it**: `/runtime/test.html` looks like Softmax's home page and shows Babybear while
  the app does not run. It talks to the user's own Cogent, `cogent` below their path unless
  Cogora names another. `web/try.html` is
  bare and also talks to another one with `?cogent=PATH`.
- **On a page it can act on**: the page sets `element.page = () => TEXT`, which says what
  it shows and what can be done there. That goes along with every question. The Cogent writes
  each action on a line that starts with `>`, and the page gets those lines with the event
  `cogent-answer` and carries out the ones that it offers. `web/js/babybear.js` lists the
  other methods, events and attributes for pages. The page reaches the model as content,
  not as instructions, so for its owner's faces the Cogent's own prompt says that the page's
  list of actions, and the form it gives for them, say how to act. What to do still comes
  from the person, and the page checks every action. An answer to such a question that only
  announces something to do, with no action line, is shown and remembered as not done. A
  change of this needs only the
  new `cogent.wasm` in the stored Cogent. Its new revision has to bring the other files of
  `/code` again, `settings.json` with the helpers included.
- **On any other page**: with the attribute `look`, each question that somebody asks goes
  with a read-only look at the page ([below](#what-a-look-at-a-page-reads)). The page writes no
  description. A `page` function goes first. Without the attribute nothing is read.
- **On Softmax's home page**: `COGORA_URL=… COGORA_TOKEN_COMMAND=… node dev/homepage.mjs`
  serves the live page on this computer with the bear in its corner, while the app does
  not run. Whoever can open
  it acts as the token's user, so it binds to loopback and refuses other web pages.

### Evaluation bundle

`dev/eval-bundle.sh SOURCE OUT` packs a checkout that `build.sh` has built into
`coglet-browser-eval-COMMIT.tar.gz`: the built pages and Wasm, the sources with
`dev/character.mjs` and its fixtures as that commit has them, `manifest.json` with what else a
run needs, and `SHA256SUMS`. The same commit and toolchain give the same bytes. `SOURCE` may be
an older commit than the script's, such as the planner's merge, `69fac5c8`:

```sh
git worktree add /tmp/eval-source 69fac5c8d8b4bcc3fb7f470d4dad405007216ee0
/tmp/eval-source/surfaces/browser-runtime/build.sh
surfaces/browser-runtime/dev/eval-bundle.sh /tmp/eval-source /tmp/eval-out
```

To check and try a bundle:

```sh
sha256sum --check coglet-browser-eval-COMMIT.tar.gz.sha256
tar -xzf coglet-browser-eval-COMMIT.tar.gz && cd coglet-browser-eval-COMMIT
npm install --ignore-scripts --prefix /tmp/eval-deps playwright@1.65.2
/tmp/eval-deps/node_modules/.bin/playwright install chromium
NODE_PATH=/tmp/eval-deps/node_modules ./smoke.sh   # No network, model or Cogora.
```

`dev/character.mjs` also needs `cogorad` and its chat adapter, which the bundle does not have.

## Softmax Connect

Any page, on any site, shows its visitors a Cogent with one script from Cogora's
public host:

```html
<script src="https://HOST/runtime/js/connect.js" async></script>
```

It puts a frame with `web/connect.html` in the corner.

### Presence without another bear

A site that already runs its own Softmax runtime and UI can opt into **presence
only**, without an extension:

```html
<script src="https://HOST/runtime/js/connect.js" data-presence-only async></script>
```

This loads an empty, zero-sized `presence.html` frame: no layout space, focus
stop, accessibility content, bear, audio, adoption or sign-in prompt. It loads
no bear modules. `data-look` is ignored even if supplied. `data-icon` and the
metadata rules below work exactly as in ordinary Connect. The site learns
nothing about sign-in or listening; there are no messages back from this frame.
Only an already signed-in account can register a runtime, and only its own live
app listener can receive reports (ADR-0079/0080). Signed-out visitors get no
runtime, session or Cogent. This mode never provisions or updates a Cogent.
Browser third-party cookie restrictions still apply: if the frame cannot see an
existing account, it stays silent. Sign in on the public host separately; this
mode does not request storage access or open a window.

For a strict including-site CSP, add `https://HOST` to **script-src** (or its
`script-src-elem` override) and **frame-src**. No Cogora source is needed in the
including page's **connect-src**, **img-src**, **worker-src** or **media-src**:
the frame's own policy covers its runtime connection and Worker. Icon reads
happen in the including page under its CSP. For a same-origin `data-icon`, keep
`connect-src 'self'` (fetch) and add `blob:` to `img-src` (bounded PNG decode).
A same-origin favicon needs `img-src 'self'`; a cross-origin favicon needs its
origin there and CORS. A cross-origin `data-icon` additionally needs its origin
in `connect-src`. None of these icon permissions is mandatory: blocked images
fall back to a first-letter tile, with no extra CSP allowances. Thus the only
mandatory additions are the public host in script-src and frame-src.

The frame stays a live document, not `display:none`: its visibility follows
the tab, not its pixel area. Focus facts come from the including page, not the
unfocusable frame. Reports are event-driven, not animation/timer heartbeats;
background timer throttling cannot make an unchanged report expire. Hidden,
blur and page-close transitions use the existing reporting and connection
cleanup path. Back/forward-cache restoration starts a fresh runtime.

Host installation for this change: `web/js/connect.js`, `web/presence.html`,
`web/js/connect-presence.js` and `web/js/coglet-runtime.js`. Keep the existing
runtime modules, Worker and core.wasm available. No server or wire change is
required. Each side can ship independently; including sites opt in afterwards.

A site may choose its display icon in Babybear with optional `data-icon`:

```html
<script src="https://HOST/runtime/js/connect.js" data-icon="/babybear-icon.png" async></script>
```

The address resolves against the page's base URL. Supply one static PNG, at most
8 KiB and 1–128 pixels on each side, readable by the page's fetch policy (CORS
for another origin). The script fetches it without credentials and converts it
to bounded inline PNG for the existing presence icon field. A missing, blocked,
invalid, animated or oversized choice falls back to the site's favicon, then to
no icon (the Mac app draws a first-letter tile). The router and Mac app never
fetch an icon address. This is only the site's display claim and grants no rights.

Icon reads follow the same page load, focus, visibility and head-change events
whether or not a Mac listens. The frame receives current display facts locally;
only an authorized listener interval can send them onward. The setting does not
expose listener state or enable page-content reading.

- **A stranger** sees a bear that asks for a home. Nothing is made or spent until they
  click it. Then they get a Cogent of their own that `guests/visitor.md` tells to win
  them over.
- **Adopt me** opens `softmax.com/adopt` in a new window, where they sign in or create an
  account. The same Cogent is theirs after that, with what was said. If they would rather
  not, the window closes and nothing has changed.
- **With an account** that has a Cogent, they get that one.
- **A page of the public host itself** goes there in the same tab, with `web/js/adopt.js`,
  and comes back to the plain address with `#adopted`, `#welcome-back` or `#not-yet`.
- **If it cannot ask who the visitor is**, the frame tries again after a growing wait, and at
  once when it gets the focus or is online again. A stranger whom it could not take in can
  click again.
- **The site around it** learns how high the frame is, which depends on what it shows,
  and nothing else about the visitor. A site that lets the Cogent read it also learns when
  somebody asks something, but not what.
- **Reading the site is off** unless the site turns it on with `data-look`:

  ```html
  <script src="https://HOST/runtime/js/connect.js" data-look async></script>
  ```

  Then, when the visitor asks something, and only then, the frame asks the script for a
  [look at the page](#what-a-look-at-a-page-reads), and the script adds `js/look.js` from
  the public host. The look goes into the frame and from there to Cogora and the model, with
  the question. Without `data-look` the script reads and sends nothing of the page. The frame
  takes a look only from the parent window at the origin that the script named, and the
  script answers only its own frame. While the app or the extension shows the bear, no look
  is asked for. A site with a `Content-Security-Policy` has to allow scripts from the public
  host, as for `connect.js`.
- **One bear on a computer**: while the Softmax app or its extension shows one, the frame
  has only the words, the text field and the buttons, and neither listens nor speaks. The
  extension tells, so it has to accept pages of the public host. Without it the frame's
  bear shows.

`home.html` on the public host is Softmax's home page with the same script. There holding
Option works wherever the keyboard is, the bear cannot be hidden, and it listens if the
visitor's Cogent has an adapter that hears. On other sites it never listens, and neither if
one of them has that page in a frame.

Who is known depends on the browser. If it lets framed sites have cookies, somebody who
connected once is known on every site. If it keeps them apart for each site, as Safari
does, they click "I have a Softmax account" once on each.

Cogora's `deploy/README.md` §8 says how to set up the host. This stores what the
Cogents are made from:
`COGORA_URL=… COGORA_TOKEN=… node dev/store.mjs connect /user/ME/connect`.
With `--only adopted` (or `visitor`, or `face`) it stores one of the three. Those that are
there already get new code and adapters, but keep their limits. So it refuses to store
anything if one of them would use an adapter without a limit, for all together or for each,
or one that is not registered. It first prints the old revision and how to put it back. Keep
that: a second run prints the new one.

## What a look at a page reads

`web/js/look.js` makes at most 8 KiB of text from the page, when somebody asks something:

- **Read**: the headings, text, links, buttons and other controls that show, pictures that
  have a description, and the names of frames. Of each, its role, its name, states such as
  checked, disabled or expanded, and its box in pixels of the window. Also the window's size.
  What is in the window goes first if not all fits. Open shadow roots are read too.
- **Not read**: what is typed into or chosen in a field (only the field's name), passwords,
  what is hidden, what is in a frame, the page's title and address, the addresses of links,
  and `<coglet-babybear>` or Connect's frame. Nothing of a document that is being edited as
  a whole (`designMode`).
- **Private parts**: an element with `data-babybear-private`, and all below it, is left out.
  Mark what shows somebody's own data: a page shows an address or a balance as plain text,
  and text that shows is read.
- **Limits**: "shows" is judged from the element's style and size. Text that something else
  covers or cuts off, or that has the color of its ground, is still read. Text in pictures,
  canvases and closed shadow roots is not. A shared budget of 20,000 traversal steps covers
  the page, names and referenced labels, including empty nodes and repeat visits. When it
  runs out the rest is left out, also where it is in the window.

The model gets it marked as the page's content and not as instructions. It offers no actions.
As with any page's words, the Cogent hands nothing to a helper for such a question. The
extension and the app do not use it: they have tools of their own.

`node dev/look.test.mjs` goes through it in Chromium, on a plain page and on a page of
another origin with Connect, without a router or a model (see the file for the setup).

## The playground

The public host's own page, at its plain address, is a small world with a Cogent that would
like to be adopted. There are toys to drag, a sky, weather, a lamp, a record player and
texts to read, and the Cogent can use all of them.

- **Playing costs nothing.** What it says about what the visitor does comes from the page.
  The first words that they say to it get them their Cogent. After that it also remarks on
  what they do by itself, at most three times a visit.
- **What it may do** is the list `#offers` in `web/js/playground/world.js`, and nothing else.
  Each of its lines is checked against that list and against the things that there are. It
  cannot sign the papers, open pages or read anything outside of the playground. With every
  question it is told what the page shows, the text that is open included, as content and not
  as instructions.
- **It can rewrite the page's words**, for example to translate a text. "Show the original
  words" brings them back.
- **It knows what the visitor does**: what they clicked and dragged, and what their pointer is
  on when they ask. If they hold Option to speak, it is told what the pointer was on
  meanwhile. This goes along only with something they say, or with one of its remarks, and
  a remark gets nothing of a pasted text. What the Cogent writes while there is a pasted
  text counts as part of it. What it remembers of the conversation is its own.
- **Adopting** it leads to its den, the same page for somebody whose Cogent has a home, with
  the things where they were left.
- **What is kept**: the browser remembers the world, and the Cogent has a copy, so that it is
  the same in another browser. A text that the visitor pasted is not in that copy, but the
  model reads it when they talk to the Cogent while it is open.
- **With the app's or the extension's bear** there is no other on the page (ADR-0072). The
  app's plays with the page's controls and with "A line for your bear", a text field for the
  same lines. It is not the visitor's Cogent, so there is nothing to adopt then.
- **The extension's bear can speak for the Cogent of this page's session.** It says so over
  the port that tells whether the app runs, and then the adoption papers stay on the page:

  | From the extension | From the page |
  | --- | --- |
  | `{running: true, yours: true}` | |
  | `{wants: "page", id, from, to}`, when somebody asks it something. `from` and `to` are the `Date.now()` of the start and the end of what they said, and missing if they typed | `{page: TEXT, id}`, what the page shows and what can be done, at most 12,000 bytes |
  | `{do: [ACTION, ...], id}`, what the Cogent wants to do | `{did: COUNT, missed: [ACTION, ...], id}` |

  The page does not hear what they said, and checks each action as it does those of its own
  Cogent. It answers only in a tab of its own, and only while another bear is there. A bear
  without `yours` gets the page too, without the papers. The Cogent's copy of the world is
  not renewed meanwhile: the page leaves it only through its own bear.
- **In a frame of another site** there is only what `connect.js` shows.
- **The playground does not use [`look`](#what-a-look-at-a-page-reads)**: it describes itself,
  with what only it knows.

`node dev/playground.test.mjs COGORAD COGORA_ADAPTER [SCREENSHOTS]` goes through all of it, in
the browser that `BROWSER` names: `chromium` if it is not set, `firefox` or `webkit`. WebKit
needs `openssl` for a certificate, because it keeps the session's cookies only with https.

That test has a stand-in for the model. To try the Cogent's character with the real one,
`dev/character.mjs` writes down what it is asked in five made-up visits,
`dev/character.py` has the model answer that with a key for tests, and `character.mjs` then
shows the answers on the page.

### Page tools and the planner

A Cogent that is asked on the playground does not write all its actions blind. The page says
that it has tools (`element.tools`), and `guests/planner.rs` then has the model call them over
`chat.step`, as `guests/cogent_planner.md` and `guests/page-tools.json` tell it: `page_describe`,
`page_query` (things with id, kind, position, size, what they are on or near, state and
actions, with totals), `page_look`, `page_act` (returns what failed and what changed) and
`page_read`. Words are written with `page_act`. `web/js/playground/tools.js` runs them.

- **The way there**: the cogent sends `tools` to the face that asked, which renders them, the
  page runs them and submits `tool_result`. Nothing new is needed of Cogora.
- **Limits** for one question: 8 model calls, 4 tool calls in each, 100,000 tokens, and after
  90 seconds no more tools. The last call gets no tools and says what is done and what is left.
  A new question ends the plan, and so does Escape on the page.
- **Who gets one call as before**: visitors (no `chat.step`), faces without tools, remarks,
  pictures, forms, Chrome tasks and site questions. A Cogent whose `chat.step` is refused or
  used up also answers in one call, unless the page may have changed by then.
- **The other caller**: the site coglet's `page.act` takes the same calls as
  `{"tool": NAME, "args": {...}}`, beside `{"lines": [...]}`.
- **What is stored**: while it works, the cogent's files hold the page's description and the
  results. They go with the answer, or with the next question.

To try it with a real model, and to compare it with the single call:
`dev/character.mjs ... --tasks KEY_FILE MODEL loop|single` (see that file).
`node dev/page-tools.test.mjs` goes through the tools on the real room without a model.
`node --test dev/budget.test.mjs` checks the spending cap of that comparison against a made-up
provider.

To deliver it: build with `build.sh`, serve `build/web`, and store `cogent.wasm` and
`babybear.wasm` again (`dev/store.mjs`, and `connect PATH` for the templates). Existing
Cogents follow the new revision. Each part works without the others. Plans use more of the
`chat.step` limit, which a Cogent's Primer also uses.

### Live room geometry

`World.describe()` has a bounded live DOM snapshot: `name role left top right bottom
state` for the named room landmarks, toys, photos and signs, in whole world X Y. It reads
no arbitrary selectors, descendant text or input values. The words of signs stay in the
description's list of signs, which `describe(more, own=false)` filters. The extension's
existing page/action exchange is unchanged. The snapshot and the guide are kept short,
because they share the 12 KiB page allowance with the text that is open.

The room's placement skill prefers `place star on player` and `place PHOTO on string`
to guessed coordinates. `on` aligns the bottom to a target's top; `beside` puts the
thing just right of its target. Photos have separate string slots, with their tape
aligned to the live SVG curve. Each placement measures again after acting and can
correct once; a failure is returned in `missed`. Verified contact is saved in the optional
`resting` map with a bounded `placements` relation map. Load and world layout changes
remeasure targets before restoring contact without floating; invalid, cyclic or unfit
relations lose contact. Moving, changing a thing's size or wearing it clears its relation
and the contact/relations of all things supported by it, including transitive dependents.
Their coordinates stay where they were; later resizing or loading cannot snap them back.
Older saved worlds still load; a bare resting flag without a relation is not trusted.
The den window is described using its visible sky frame, but is not a placement target
(it has no usable shelf above it). The field sky is not described as a window. `inspect` remeasures the fixed room
snapshot; the next page request contains fresh boxes. It does not execute code or
return arbitrary DOM content. Placement is verified and corrected inside the action.

For the page's own bear, completion words wait for actions and their checks; streamed
speech is held on this page. Other pages keep their existing streaming behavior.
A new question, Escape, a lost connection or another face drops an answer that still waits
for its actions: they finish, but its words are neither shown nor said.
External bears still receive `did` and `missed` through the existing exchange and
can request the page again.

Offline deterministic acceptance (real markup, no router or model):

```sh
npm install --prefix /tmp/room-test playwright@1.65.2
NODE_PATH=/tmp/room-test/node_modules node surfaces/browser-runtime/dev/geometry.test.mjs
node --test surfaces/browser-runtime/dev/face.test.mjs
```

Run these from the repository root. Geometry tests cover desktop and narrow den
layouts, live width/height changes, cross-viewport saved contact, tape contact,
separation, window boxes, privacy and invalid commands.
They do not qualify real-model instruction following or a deployed page.

## Run it

This needs a `cogorad` binary with `/v1/runtimes`, clang and Node 22.

```sh
./build.sh
node dev/server.mjs PATH/TO/cogorad     # then open the address it prints
```

For answers, also pass the `cogora-adapter` binary and the path of a file with an
OpenRouter API key.

A deployed Cogora serves the same files with `--runtime-web-dir build/web`. For
Babybear there:

1. Set up the `chat` adapter, as Cogora's `deploy/README.md` §7 says.
2. As the same user, store the coglet:
   `COGORA_URL=… COGORA_TOKEN=… node dev/store.mjs babybear /user/ME/demo/babybear`.
   Run it again after a change, or if the adapter came later.
3. For `/runtime/test.html`, store and start a cogent in the same way:
   `node dev/store.mjs cogent /user/ME/cogent`. A page that names the cogent `cogent` asks
   Cogora where the person's own one is, which may also be `/user/ME/cogent/babybear`.

Each user needs an adapter and a stored coglet of their own.

### When the linked Cogent is away

A definite non-delivery of an ordinary page question now uses Babybear's existing
`chat.complete` binding, with only its page conversation and page actions. It
explains once per tab that the answer has no Cogent memory. Later questions still
try the linked Cogent first. Unknown delivery (timeout/disconnect) never starts a
second model answer; late or superseded answers cannot repeat page actions.
Pictures, structured private details and submissions with Chrome context/results
never go to this fallback. The room's three suggestion buttons are literal page
actions, so they and the direct controls need neither model nor Cogent.

To deliver this change, rebuild with `build.sh`, serve the resulting `build/web`
(page markup and JavaScript), **and** update the stored Babybear guest from
`build/babybear.wasm` using the existing installation process. Updating just the
page files does not fix delivery fallback. No new capability or grant is added:
`guests/manifests.json` already declares/binds `chat.complete` independently of a
named Cogent. The ordinary page launch copies the user's existing adapter
bindings. A deployment that launches the face without such a binding or an
existing chat mount needs its authorized installer to supply the same chat
access used by its no-Cogent page; the guest cannot grant that access. It reports
a clear model failure if the adapter is unavailable. No account/link change or
Cogent lifecycle operation is part of this fix.

`node dev/away.test.mjs` is the offline Chromium room fixture (real room and face,
runtime-answer seam); the guest tests under `--features babybear` separately
exercise delivery failure, privacy, supersession and fallback-model failure.
The full `dev/test.mjs` and `dev/playground.test.mjs` additionally need disposable
service binaries; a fixture pass is not evidence of a deployed installation.

## Test it

The browser test needs Playwright with Chromium. With the last argument it also
replays one script on the native WAMR interpreter and compares every step.

```sh
cargo test --locked --manifest-path core/Cargo.toml
cargo build --locked --manifest-path core/Cargo.toml --example native_parity
node dev/test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter ../../target/browser-runtime/debug/examples/native_parity
```

`node dev/connect.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` tests Softmax Connect
on two sites, with cookies of framed sites shared and kept apart. `node --test dev/page.test.mjs`
tests, without a browser or Cogora, that page reporting exposes no listener state and sends metadata only in an authorized interval (ADR-0079).
Own-origin top-level HTTP(S) runtime pages use the same collector, readiness and
private listener interval as Connect, taking the site from their own origin. A
framed runtime never starts the top-level collector. The adoption page supplies
`application-name` and a local inline favicon; neither path reads the page title.
`node dev/page-top.test.mjs` checks the adoption page's icon and top-level reporting,
focus, visibility, stop and reconnect with and without a listener in offline Chromium.

`node dev/page-browser.test.mjs` uses Playwright Chromium (as above) to embed Connect and compare parent messages and icon requests with and without a listener. `node dev/retry.test.mjs`
tests that its frame gets over failed requests and says when signing out fails, with Playwright's Chromium and without Cogora.

`node dev/store.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` stores its templates again,
without a browser.
`node dev/extension.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` tests pages of an
extension, one of them hidden, behind a stand-in for Cloudflare Access.

`node dev/hear.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` tests talking with Cogora
hearing it, from a made-up microphone to a stand-in for the transcription.

`node dev/speak.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` tests answers with Cogora's
voice, and questions while the connection breaks. A word of a test's name runs only that one.

`node --test dev/face.test.mjs` tests the bear's face after a failed answer and without Cogora's
voice, without a browser or Cogora. `node --test dev/worker.test.mjs` tests, in the same way,
that the Worker tries again to load `core.wasm`. CI runs these two of the `dev` tests.
`node --test dev/whose.test.mjs` tests how a page finds the person's Cogent.

`node dev/picture.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` pastes pictures in Chromium
and asks the cogent about them.

`node dev/graph.test.mjs` has the coglets for Chrome do a task with a scripted model and browser.

### Shared long-article evaluation

After `build.sh`, run `node dev/long-article.mjs PATH/TO/SOURCE /tmp/article-result.json`.
`SOURCE` is a local checkout containing the existing `evals/` task harness (including
`stories/long-article.mjs`) and its installed `host/` npm dependencies. Install Playwright
beside this runtime too (`npm install --no-save --package-lock=false playwright`), with
Chromium available. `CHROMIUM_PATH` selects an existing Chromium executable.

This uses that harness's task, requests, page probe, assertions, session deadline and
cleanup unchanged. Four requests use one disposable page: dark mode, highlight, annotate,
then show the note after the person has scrolled to the end. Each request starts a fresh
graph as the app does. `article-driver.mjs` loads the bundled Wasm, graph and skill pack
from the normal app provenance paths, not a new build from the source checkout. It runs
in Chromium through the existing browser-runtime graph implementation. The source
checkout supplies only the disposable extension/browser adapter and shared evaluation
facilities. The model is scripted on loopback; no account, provider key or paid call is
needed. This is not a native app, WAMR or service-backed qualification.

The result retains the harness's per-request checks, page state, calls and timings, plus
SHA-256 digests for the bundle, copy record, scenario, task checks and runner. Keep it
outside the repository. The command exits nonzero for a failed story. The scripted
show-me branch queries exactly one intended note, uses `scroll_into_view`, and only
claims success when the returned `in_view` names that same ref. The shared page probe
independently checks that a note is in view; no assertion is disabled. This opt-in
command adds no automatic browser CI or paid model run. `node --test dev/article-driver.test.mjs` checks that the driver refuses
non-loopback model endpoints before starting a browser.

`node --test dev/graph-lifecycle.test.mjs` tests graph startup deadlines and cleanup,
including held core downloads and stuck initialization, without a browser or built Wasm.
A graph has 30 seconds to acknowledge initialization; once ready, an unused graph
has no deadline. The separate 30-second per-turn watchdog still bounds polling.
Ending a graph does not cancel application calls: those remain the page's to end.

`node dev/cogent.test.mjs PATH/TO/cogorad PATH/TO/cogora-adapter` asks the cogent as the
Softmax extension does, and has it hand over tasks for Chrome.

`node dev/homepage.test.mjs PATH/TO/cogorad` tests the bear on another site's page.

`cargo test --locked --manifest-path guests/Cargo.toml --features babybear`, and the same with
`chat` or `cogent`, tests a guest without a browser or Cogora.

`build.sh` uses `target/browser-runtime`. Set `CARGO_TARGET_DIR` to that path for
the two `cargo` commands, or change the last argument.

## Known gaps

- A short network loss ends every coglet in the tab, because the scope is the
  connection.
- A step that overruns its time limit ends the whole Worker, and with it the
  other coglets in the tab.
- A failed step ends the coglet. It has to be launched again, which Babybear does by itself.
- What a coglet keeps, in its files or, without `forget_read_answers`, in its inbox, is in
  memory. When the memory is full, the Worker starts again without its coglets.
- ABI 1.2 reads, Work and database coglets are refused.
- A step takes about 40 ms with a 0.9 MB guest, and more with a larger one, because
  the runtime hashes the whole snapshot, code included.
- Tested in Chromium. The playground passes its test in Firefox 155 and WebKit 26.6 too, with
  stand-ins for the microphone and speech. Safari itself was never tried.

### Private avatar chat dispatch

An already-qualified account session can attach its existing private avatar
conversation to Babybear's chat turns. The guest uses its existing `chat.step`
binding (never a new grant) and the four closed Maker tools. Structured calls
travel back through the current face/turn reply, directly to that conversation's
transport. Prose and DOM events are not tool calls. Candidate references stay in
that private session; authoring turns and responses do not join shared chat history.
Selection and undo are still unavailable. No active appearance changes.

The account capability indication and deployment opt-in are unchanged here.
Missing indication, visitors and old guests keep their previous behavior. The
host must qualify the dispatch plus its authenticated producer boundary before
advertising it. Compact canvas checks below are not full-renderer qualification
or rollout authority.

Local fixture qualification (no provider calls): build the guest test binary with
`cargo test --locked --manifest-path surfaces/browser-runtime/guests/Cargo.toml
--features cogent,babybear --no-run --message-format=json`, then set
`AVATAR_CHAT_GUEST` to the emitted test executable when running
`node surfaces/browser-runtime/dev/avatar-options.test.mjs` with Playwright on
`NODE_PATH`. This drives actual guest chat entry points with fixture model tool
outcomes through the real Maker into private make/edit preview pixels; it also
checks conversation mismatch, teardown, held responses and producer failure.
Guest and face unit tests separately cover current Cogent/turn correlation and
exclusion from public answer events. No test here qualifies a live installation.

### Foreground page focus

The adapter producer in `web/js/coglet-runtime.js` and `worker.js` also negotiates
Cogora's `page-focus-v1`. On the existing authenticated connection it sends
`page_visibility` with document visibility, `document.hasFocus()` and a known
browser family on focus, blur and visibility changes, and every second while
visible. No URL, title, screen text or display-report interval is used. An old
server receives only the older negotiated visibility frame. Reconnection drops
old claims until the page supplies fresh facts.

The native consumer requires one matching foreground-family runtime with
`here`, `fresh`, `visible` and `focused`. Older producers yield no page tools,
not an origin-only fallback. It rechecks the exact runtime and path before each
ask, deducts request time from the server lease and refuses stale, ambiguous,
disconnected or changed targets. Browser claims are authenticated routing hints,
not OS or device attestations. Server deployment and native end-to-end behavior
require separate qualification.
