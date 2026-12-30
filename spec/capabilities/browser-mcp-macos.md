# Browser, MCP/SaaS, and supervised macOS capabilities (proposed)

> **Names on this page.** The prose says *adapter* and *router* ([ADR-0020](../../docs/adr/0020-vocabulary.md)). Identifiers, file names and wire names still say `surface` and `hub` until the rename lands; they mean the same things. The runtime's own dispatcher is called the *event router*.

Decision: [ADR-0049](../../docs/adr/0049-softmax-mac-companion-adapters.md).
Imports [common conventions](../conventions.md), [adapter protocol](../surface-protocol.md),
and [Secrets and adapters](../../docs/cogent-design/secrets.md).
`MUST`, `MUST NOT`, and `SHOULD` have their RFC 2119 meanings.
These capabilities are provisioned through three separate single-namespace
[ADR-0022](../../docs/adr/0022-embedded-product-catalogs.md) trusted product
extension catalogs under `spec/catalogs/`:
`browser.catalog.v1.json` (namespace `browser`), `mcp.catalog.v1.json`
(namespace `mcp`), and `macos.catalog.v1.json` (namespace `macos`), with closed
CDDL/JSON schemas in `spec/messages/{browser,mcp,macos}.{cddl,schema.json}` and
golden fixtures in `spec/fixtures/{browser,mcp,macos}/cases.json`. Every entry,
operation, and exclusive resource obeys the single-namespace
`<namespace>.<component>` rule and the float-free, binary-free core
deterministic CBOR profile with closed records and bounded lengths. Frozen
`spec-v0` files remain unchanged.

---

## 1. Signed-in Chromium browser adapter (`browser.control` / `browser.sensitive` / `browser.history` / `browser.cookies`)

### Architecture and trust boundary

Instead of launching an unauthenticated headless browser, Softmax pairs a
signed Chromium extension (supporting Chrome, Arc, Brave, Edge, and Vivaldi)
with a bundled native messaging helper (`Contents/Helpers/SoftmaxBrowserHost`).

- **Authenticated Unix domain socket (`0600`, no TCP loopback):**
  `SoftmaxBrowserHost` communicates with `Softmax.app` / `cogletd` strictly over
  a private `0600` Unix domain socket inside a `0700` user-owned runtime
  directory (`~/Library/Application Support/Softmax/run/`). No `127.0.0.1` TCP
  loopback port is opened. Because Chromium spawns `SoftmaxBrowserHost` rather
  than `Softmax.app`, `Softmax.app` atomically writes a fresh per-session
  256-bit random bearer token to `0600`
  `~/Library/Application Support/Softmax/run/browser.token` on launch (unlinking
  it on exit); `SoftmaxBrowserHost` reads that token on connect, and the server
  MUST independently verify peer UID (`LOCAL_PEERCRED`), peer code-signing
  identity (`LOCAL_PEERPID` / `LOCAL_PEERTOKEN` validated via
  `SecCodeCopyGuestWithAttributes` against Softmax's Apple Developer Team ID and
  the `SoftmaxBrowserHost` signing identifier), and the bearer token so no
  unsigned or foreign same-UID process can impersonate the host.
- **Per-browser pinned extension allowlists:** Each browser's Native Messaging
  host manifest (`~/Library/Application Support/<Browser>/NativeMessagingHosts/com.softmax.browser.json`)
  is installed ONLY while that browser is paired. A team-signed Softmax app MAY
  pair an installed browser whose identities are pinned without asking (ADR-0056);
  turning the browser off in Settings MUST remove the manifest and MUST persist, so
  the app never pairs it again by itself. Pairing MUST NOT allow any origin or
  relax consent: an origin still needs the person's permission in Chrome, and
  `browser.commit` still needs native confirmation. The manifest MUST list ONLY
  that browser's exact pinned store extension ID in `allowed_origins` (e.g., the
  Chrome Web Store ID for Chrome/Arc/Brave/Vivaldi; the Edge Add-ons ID for
  Edge — no wildcard origins, and development extension IDs MUST NOT appear in
  release builds). `SoftmaxBrowserHost` also verifies its parent process
  code-signing identity against known Chromium browser bundle/Team IDs before
  forwarding commands.
- **One active face (ADR-0072):** The extension MAY tell pages of
  `https://cogora.nexus.softmax.com`, `https://cogent.softmax.com`, and
  `https://vulcan.nexus.softmax.com`, also in a frame on
  another site, whether a better face than theirs has their tab, as
  `{running: true | false | null}`. `true` means that the Softmax app is connected, or
  that the extension's own Babybear is on the tab or in its own window, or that the tab
  is its place while the app is away, also if the person has hidden it, because it comes when
  they call. `false` means none of these, and `null` that nobody can tell. The extension
  sends it again when it changes.
  Holding the talk key, the toolbar action, and opening `https://cogent.softmax.com` in the tab in
  front MUST bring a hidden Babybear back where it can be drawn. It MUST NOT open the
  microphone before it is back.
  A page MUST NOT draw a face or listen to the talk key before the first answer, or
  while the answer is `true`. If it can't connect to the extension, it may do both.
  `externally_connectable` MUST name only those three exact HTTPS origins (no wildcards,
  subdomains, `http://`, or alternate ports). Apart from the next rule, the
  extension MUST NOT tell a page anything else and MUST ignore what a page sends.
- **Acting on cogent.softmax.com (ADR-0072):** While the person asks the extension's Babybear
  something, the extension MAY ask the page of `https://cogent.softmax.com` in the top frame of
  the tab in front, over that port, what it shows and offers:
  `{wants: "page", id, from, to}`, where `from` and `to` are when they spoke, or missing. The
  page answers `{page: TEXT, id}` with at most 12,000 bytes. The extension MUST go on without it
  after 300 ms, MUST pass the text on only to the person's own cogent, as page content, and MUST
  NOT ask if the person blocked that site or turned off what Softmax may know of their screen. It MAY then
  send the actions of the cogent's answer as `{do: [ACTION, ...], id}`, only to the page that it
  asked. The page MUST check each against what it offers. The extension MUST NOT send the page the
  person's question. A Chrome task from such an answer MUST be treated as if it had read a page.
- **Babybear without the app:** While the app is away, the extension MAY show its own
  Babybear in the corner of the tab in front. Where Chrome lets no extension draw, the
  toolbar action MAY open one small window with it instead. Both MUST go when the app
  connects, or once the extension's own Chrome task has ended and its answer was there to
  read. The window MUST NOT open unasked. It MUST speak only for the person's own cogent. To
  someone who has none it MAY offer one to adopt, and MUST NOT create one unasked.
- **Four capability entries (in `browser.catalog.v1.json`):**
  - `browser.control`: tab management, navigation, DOM/accessibility snapshots,
    host-implemented text/table/link extraction, screenshots, non-destructive
    form filling, and scrolling.
  - `browser.sensitive`: separate grant required for irreversible or
    authenticated external side effects — submitting forms that send, post,
    purchase, book, delete, or transfer funds, accepting page dialogs,
    uploading local files, downloading files, creating bookmarks, or deleting
    cookies.
  - `browser.history`: searching the person's browsing history, under the History
    rules below.
  - `browser.cookies`: listing cookies without their values, under the Cookies rules
    below.
- **No arbitrary JavaScript evaluation under `browser.control`:** Guest-supplied
  arbitrary JS (`browser.eval`) is **disallowed** under `browser.control`. A
  `read_only: true` wire flag cannot prevent arbitrary page JS from mutating the
  DOM, invoking `fetch()` / `XMLHttpRequest`, submitting forms, or bypassing
  `browser.sensitive`. Bulk text, table, and link extraction uses host-owned,
  fixed-code extractors (`browser.extract`) running inside the extension's
  isolated world with zero guest code execution. `browser.query` takes an XPath
  expression, which is data for the browser's own evaluator. It has no effects and
  reads only the redacted copy that fixed code made of the page. `browser.edit` takes
  CSS and HTML as data. Fixed code parses them inertly and copies only listed parts
  into the page, so neither runs, loads an address nor sends anything.
- **Host-enforced `browser.batch` sensitive-effect barrier:** Every step in
  `browser.batch` MUST be checked by the extension's isolated-world executor
  before dispatch — enforcement NEVER relies on coglet honesty:
  1. **Credential / password / 2FA / passkey fields:** Unconditionally refused
     (`permission_denied`) on `input[type="password"]`, `autocomplete`
     credential/OTP/payment tokens (`current-password`, `new-password`,
     `one-time-code`, `cc-*`), and WebAuthn/passkey prompts. Neither
     `browser.batch` nor `browser.commit` may read or fill them; the coglet
     retains the tab with `why: "waiting"` and asks the user to type them
     directly.
  2. **Form submits, uploads, dialogs, and irreversible triggers:**
     `browser.batch` MUST intercept DOM `submit` events and non-idempotent POST
     form navigations, and MUST refuse (`permission_denied`, returning partial
     progress and a fresh snapshot) any step targeting or triggering
     `button[type="submit"]`, a `button` without a type that belongs to a form, a `button` without a
     type and without a form whose name has a word on the extension's list of
     answers and actions (such as Confirm, Subscribe or Refund), has no letters or
     digits, or has characters outside the Latin script, or if the page names another
     language than English,
     `input[type="submit"]`, `<form>` submission
     (including `press_key` `Enter`/`Return`/`Space` while focused inside a form
     or on a submit/action control), `input[type="file"]`, buttons/links/ARIA
     controls whose accessible name is an order, or that a host-classified origin
     rule marks, with sensitive irreversible verbs (`send`, `post`, `publish`, `submit`, `buy`,
     `pay`, `purchase`, `checkout`, `place order`, `book`, `transfer`, `delete`,
     `remove`, `archive`, `authorize`, `grant`, `sign in`), or any action
     control on a host-marked sensitive origin (checkout, banking, email send,
     IAM/admin). Native `alert`/`confirm`/`prompt`/`beforeunload` dialogs
     immediately halt the batch with `stop: "dialog"`.
     Steps that can be changed back are not final steps and MUST NOT need a
     commit: choosing an option, tab, menu item or row, ticking, sorting, filtering,
     opening and closing. The dialog rule for pages in six other languages below
     overrides this rule for clicks, checks, hovers, drags and key presses in those
     dialogs, but not for choosing from a dropdown. A link that opens a page is judged by its
     whole name, so a headline with such a verb in it can be opened. One submit is
     allowed: the search of the site itself, which is a `GET` form to the page's own
     origin with a single search field that holds what the same task typed. No other
     part of it may be ticked, name a step such as delete, or hold a secret, and the
     form is checked again after the page's own handlers. It does no more than opening
     the address it leads to.
     A `role="dialog"` is redacted and refused if it asks for or shows a secret, such as a
     password or passphrase, key, token, recovery phrase, code, PIN or TAN, or card, account
     or payment details, or if its text looks like one. This is judged on English pages and
     on pages whose `<html lang>` names German, French, Spanish, Portuguese, Italian or Dutch;
     in those six languages, social security, tax, ID, passport and driving licence numbers,
     authenticator apps and codes to scan count too. On a page that names another language, or
     none and shows no sign of English, every dialog is redacted and refused. In a dialog on a
     page that names one of those six languages, only reading, scrolling, writing in a field
     and choosing from a dropdown need no commit; a click, check, hover, drag or key press on
     anything in it does. `dismiss_banner` is none of these: it closes a dialog under its own
     rules. The rule below for a dropdown that is a menu of actions holds there too, but
     both menu names and sensitive option words are matched in English only; an option
     such as delete or send written in one of the six languages needs no commit even in
     a recognized menu of actions. A dialog
     on such a page is judged with the English words for secrets as well as that language's,
     and only `<html lang>` picks the language, not a `lang` inside the page. In an English dialog
     that asks a question in its heading or text (other than one that starts with where,
     which, what, when, who or how, or that offers help), or whose text has a word from the extension's list
     about money, signing in or steps that are hard to undo, only the names on a fixed
     list work: those that leave it, those that choose a day, size, color or filter,
     and those that show details.
     A name that would agree instead is refused, such as Cancel in "Cancel your booking?".
     Options, tabs, ticks, toggles and menu openers work there too, unless their name
     is on the lists of verbs and actions that apply outside dialogs. In any other
     dialog, a button without a name, or whose name is on those lists or on a longer
     one for dialogs, is refused. The bare answers OK, Okay, Yes, Save, Accept,
     Continue and Proceed work only in such a dialog. Apply and Clear all also work in one
     with something at stake, because filters show prices, but not if the text says that
     something is deleted, replaced, sent or lost, or asks a question under a heading that
     doesn't say to filter or sort. All of these need something in the dialog to pick,
     or a heading that says to choose, filter or sort. The heading may have no listed
     word otherwise. A box such as "Don't ask again" is nothing to pick. They are also
     refused next to a text field that isn't a search, because they would hand in what is
     written there. A number field or a slider counts as one if the dialog is about an
     offer, amount, bid, tip or price. Because price filters have such fields too, Apply
     and Clear all are refused next to them only if the dialog mentions an offer, bid or
     tip and its heading doesn't say to filter or sort.
     `dismiss_banner` follows its own rules for closing.
     An option of a dropdown is refused if the dropdown is a menu of actions and the
     option is one of the sensitive verbs or words above.
  3. **Coordinate steps (`click_at`, `drag_at`):** Coordinate steps are refused
     with `permission_denied` on origins that are not allowed or that the host
     marked sensitive. On allowed origins, before dispatching pointer events, the
     extension MUST hit-test `elementsFromPoint(x, y)`; if the hit element (or
     an ancestor interactive control) is a sensitive/submit/file/password
     target, OR lies inside a cross-origin `<iframe>` whose DOM cannot be
     inspected, `browser.batch` MUST refuse it with `permission_denied`.
  4. **No batch escalation & honest origin-allowlist defense-in-depth:**
     `browser.batch` MUST refuse sensitive steps even if the coglet also holds
     `browser.sensitive`; every sensitive effect MUST be isolated into a single
     audited `browser.commit`. Because arbitrary web apps can attach custom JS
     click handlers to unlabelled controls whose side effects cannot be proven
     from DOM heuristics alone, the barrier above is defense-in-depth backed by
     the origin policy below on `browser.control` (default-deny for origins that
     the person has not allowed).
- **Host-enforced person consent on `browser.commit` (no guest waiver):**
  `browser.commit` carries NO guest-supplied `confirm_mode` or `"preapproved"`
  field. Every admitted `browser.commit` unconditionally displays a native
  Softmax confirmation card showing `summary`, the resolved target control and
  action, and the target origin, executing ONLY after explicit user approval.
  No guest argument can waive or downgrade person consent.
- **Downloads (`download` step and `browser.downloads`):** Starting a download
  writes to the person's disk with their signed-in session, so it is a
  `browser.commit` step with the same unconditional card. The rules are:
  1. The card's origin is the origin of the file URL, not of the tab. Its target
     shows the URL without its query and says when a query was removed. A long URL
     is cut in the middle, so the file name stays visible.
  2. The file's origin MUST be allowed and granted in the extension,
     before consent and again after redirects. A download that redirects
     elsewhere is cancelled, any finished file is deleted, and the step fails
     with `permission_denied`. Only the final address is checked, so a file may
     come from another allowed origin than the one on the card.
  3. The step carries only `url`. The coglet cannot choose the file name, folder,
     method, headers or body. An existing file is never overwritten.
  4. The person's Stop cancels every running download the extension started. The
     end of a turn does not: an approved download finishes in the background.
  5. `browser.downloads` lists only downloads started by the calling task since
     the extension last started. It returns base file names, never local paths.
     It never lists the person's own downloads. On macOS each turn is a new task, so
     a later turn cannot list a download that an earlier turn started.
  6. When Chromium holds a file it considers dangerous, `needs_person` is true.
     The adapter never accepts the danger for the person, and never opens a file.
  7. A file that a page offers, or that `browser.open` reaches, also needs a card.
     The extension refuses a download from an address that a task tab, or a tab its
     page opened, asked for, or from a site it has shown. It also refuses a batch
     click on a link marked `download`. A click approved through `browser.commit`
     may produce one file for 30 seconds, unless a later unapproved step other than
     `wait_for` runs in that tab. The next batch in that tab stops with `error` when
     a file was refused.
  8. Chromium does not report which tab started a download, so rule 7 also refuses
     the person's own download from a site that a task tab, or a tab its page opened
     even before the task, has shown. This applies in any tab, during
     the task and for 30 seconds after. Rule 7 does not recognise a page that hides
     its referrer and saves from a site no task tab has shown, unless a task tab or
     a tab its page opened navigated to the file. The same goes for a page that
     drives a tab which opened it, or a tab from before the extension's worker
     started, to such a site. Nor does it recognise a file that starts more than 30 seconds after the tab was released,
     while the extension restarts, or when saved tab ownership cannot be read.
- **Bookmarks (`bookmark` step and `browser.bookmarks`):** Bookmarks tell what the
  person keeps, so both are off until the person turns bookmarks on in the
  extension. While off, they fail with `permission_denied`. The rules are:
  1. Creating a bookmark is a `browser.commit` step with the same unconditional card.
     The card shows the title and the bookmark's own origin. Its target shows the URL
     without its query and fragment, and says when either was removed. The saved URL
     keeps both.
  2. The origin MUST be allowed. The step carries only `url` and `title`.
     The coglet cannot choose the folder, and the extension refuses titles with
     control characters, invisible characters or characters that change the text
     direction.
  3. `browser.bookmarks` returns only bookmarks on allowed origins, without queries,
     fragments, folders or dates. It matches the query against the title and the
     returned URL only, so a search cannot probe text that was removed.
     It needs no card.
  4. No operation changes, moves or deletes a bookmark.
- **History (`browser.history`):** History tells what the person does outside the
  task, so it has its own catalog entry. Holding `browser.control` or
  `browser.sensitive` does not give it. The rules are:
  1. It is off until the person turns history on in the extension. While off, it
     fails with `permission_denied` and no card.
  2. The first search in a task shows a native card. A yes covers history searches
     until the task ends, even if the request that asked has expired by then. A no,
     or no answer, refuses them for the rest of the task. It never covers another
     task or another kind of data. The request has no field for approval, and the
     adapter holds the answer.
  3. The card names up to five allowed sites and how many more there are. When every
     site is allowed, it says so and names the blocked sites in the same way. If the
     person allows or unblocks a site during the task, the next search asks again.
  4. The person's Stop, a lost connection and the end of the task end the approval.
  5. Results cover allowed origins only, without queries or fragments, one entry per
     address. The address is the returned URL, so pages that differ only in a query or
     a fragment share one entry. The entry's title and last visit time come from the
     same page: of those that match the search, the one visited last. So a search can
     return an older page's title, and a time older than the last visit to the
     address. The search matches only the returned text. The returned time can be
     later than `end_ms`. The adapter drops any row that breaks these limits. Chrome
     may include visits from the person's other signed-in devices.
  6. No operation adds or deletes history.
- **Cookies (`browser.cookies` and the `delete_cookies` step):** A session cookie is a
  credential, so no operation ever returns a cookie's value, and none sets a cookie.
  Listing has its own catalog entry, like history. The rules are:
  1. Both are off until the person turns cookies on in the extension. While off, they
     fail with `permission_denied` and no card.
  2. Listing needs a native card once per task. History rules 2, 3 and 4 apply to it.
     A yes for history does not cover cookies, nor the other way round.
  3. A list covers one allowed origin, given exactly, such as `https://example.com`. It
     returns only name, domain, expiry time, `secure` and `http_only`. The adapter copies
     only those fields.
  4. A list covers only cookies whose domain is the origin's own host, on any path. It
     leaves out a cookie that a parent domain set, because other sites get it too.
     Cookies ignore ports, so a list covers the host on every port. An `http` origin
     never shows `Secure` cookies.
  5. Deleting is a `browser.commit` step with the same unconditional card, each time.
     The card shows the origin and every name in full. A step takes 1 to 8 names, and
     fails with `invalid_argument` when they do not fit on the card together. The card
     says that subdomains can be affected, because a cookie that the host shares with
     its subdomains goes too.
  6. Deleting covers the same cookies as a list of that origin. A success does not
     say whether a name existed. When Chromium keeps a named cookie, the step deletes the
     others and fails with `unavailable`, which shows that one of the names exists.
  7. A cookie name with spaces, separators or characters outside visible ASCII is left
     out of a list and cannot be deleted. `truncated` is then true.
  8. Chromium shows the extension a cookie without the `Secure` flag only when the person
     has allowed the site's `http` address there too. Cookies partitioned by top-level
     site are not covered. A list does not report either as missing, and a delete
     succeeds although such a cookie stays.
  9. An allowed origin with a port also needs the host's address without the port
     allowed in the extension, because Chromium ignores ports for cookies.
- **Task tab groups:** Every agent-opened tab (`browser.open`) MUST be placed
  into a named Chromium tab group scoped to the coglet's task beside the user's
  active tab so the user can observe all agent work live. When a task ends, the
  adapter closes every task tab that was not explicitly retained via
  `browser.keep`.
- **Tabs that a step opens:** When a `browser.batch` step makes its task tab open
  another one, such as through a link that asks for a new tab, that tab becomes an
  owned task tab and the batch returns it in `opened`, at most 8 for each batch.
  1. The first address and the address it settles on MUST both be on an allowed
     origin that Chromium also permits, and the tab MUST be in the same window.
     Until these checks pass, every operation on it is refused, and no guest is
     told of it.
  2. It has the same sensitive-effect barrier, network barrier, ownership and
     clean-up as a tab from `browser.open`.
  3. Any other tab stays the person's, and `opened` leaves it out: one on another
     origin, one whose address has not settled in time, one opened by
     `browser.commit`, and one that opens while no step that can open tabs is
     running. Chromium does not say who opened a tab, so one that the person opens
     from the task tab during such a step cannot be told apart.
  4. It MUST NOT take the screen from another tab that the person was looking at.
- **Acting on the user's current tab:** When a coglet acts on the user's
  already-open tab, the adapter joins that tab to the task group while working,
  returns it on completion, and MUST NOT close it or load another address in it.
  Joining is a host decision and no guest operation. The Mac app offers it only to its
  own paired router ([ADR-0061](../../docs/adr/0061-chrome-tabs-that-are-already-open.md)):
  1. It joins only the tab in front of the last focused window, on an allowed origin. A
     refusal says nothing about the page.
  2. It MUST be the first use of Chrome in the turn. After any page or browser data has
     been read in the turn, the app refuses, so that a page cannot steer the router to it.
     The person's own tab from an earlier turn is refused then too.
  3. The same barriers apply as in any other task tab.
- **Where the person is looking:** The Mac app MAY ask what the person has in front of them
  ([ADR-0063](../../docs/adr/0063-screen-facts-with-each-request.md)). It sends
  `attention: true` in the private context of a `browser.tabs` request, and the answer then
  has an `attention` field. This is a host decision and never part of a guest's result:
  1. Without that field the extension MUST NOT note anything. `attention: false`, a lost
     connection or a restart MUST make it forget, and open pages MUST stop noting.
  2. The answer MUST NOT hold words that a page wrote. Those come only with a tab that a task
     has joined, and pass the same redaction as a snapshot.
  3. It MUST leave out private windows, blocked and unpermitted sites, password, payment
     and code fields, and what a form field holds. Text selected in a rich editor MAY come
     with a joined tab, since a snapshot has it too.
  4. It keeps at most 20 clicks for at most 10 minutes, in memory only. Events that a page
     made up MUST NOT count.
- **Going on in a tab from an earlier turn:** The Mac app MAY join a tab that one of its
  own last 8 browser tasks kept open or had joined. It names those tasks itself. The
  extension MUST refuse a tab that has since been closed, moved to another window or
  group, or taken to an origin that is not allowed, and the person's own tab once it is on
  another origin. A tab that was kept stays open after the later turn too. Between turns
  no task controls the tab and its network barrier is off.
- **Origin policy & toolbar kill switch:** Only `http://` and `https://` origins can
  be allowed, never `chrome://`, `chrome-extension://`, `file://`, `javascript:` or
  `data:`. An "allowed" origin is one that passes these rules (ADR-0060):
  1. The person has granted it in Chrome. This grant starts empty.
  2. The person has not blocked it in Settings. A block MUST cover the site's
     subdomains, both schemes and every port, and MUST win over any other rule.
  3. If the person chose "Only use sites I choose" in Settings, the exact origin is
     also on their list there. This is off by default.
  The app sends `all_sites: true` with each request when rule 3 is off. The extension
  MUST treat any other value, or none, as rule 3 being on, so an empty policy allows
  nothing. With `all_sites`, the extension MUST check rule 1 itself for page access,
  bookmarks and history. Clicking **Stop** in the
  extension toolbar immediately cancels every in-flight browser action, closes
  agent-side control for the active turn, and emits `browser.stopped` (adapter
  `Kill` semantics).
- **Restart after Stop:** The app MAY send `can_restart: true` with `task.begin`. If the
  person stops that task, the extension shows for a limited time that it is stopped. If they
  click the toolbar icon in that time, it sends `{"type": "restart"}` once. The extension MUST NOT
  send it otherwise, because an older app closes the connection. A restart carries no
  authority. The app MUST start a new task from the person's own request, MUST NOT resume
  the stopped one, and MUST ask again for every approval.
- **Turning the extension off:** While no task runs, a click on the toolbar icon MAY turn the
  whole extension off, and the next click on. This MUST outlast a restart of Chrome, and the
  icon MUST show it. While the extension's own voice is heard, such a click MAY instead only
  stop the voice. While it is off, the extension MUST answer every request except
  `task.end`, `extension.status` and `extension.enable` with `permission_denied` and
  the message "Softmax is turned off in the extension". Out-of-band Kill MUST still
  revoke work. It MUST NOT run a task, show a face or listen to keys.

### Native extension switch (ADR-0082)

These are private app-to-extension JSON operations on the **existing authenticated
native messaging connection**, not browser capability operations, paired-router
model tools, app-adapter controls, or web-page messages. No catalog grant permits
calling them. The socket, peer signatures, token, pinned extension origin and
paired-browser checks above MUST all remain in force. They MUST NOT install,
pair, update or enable a browser-disabled/uninstalled extension. A disconnected
extension is unavailable, never known to be off or on.

Requests retain the existing closed `{id, operation, args, context}` envelope.
`id` is 32 lowercase hex characters; `context` is the existing native task context
(with a setup-only `task_id`, not a task begin or ownership grant). No new hello
version is required. Native Swift `BrowserExtensionControl` is the validator for
these private records; the CDDL/JSON schemas and catalog for guest `browser.*`
operations do not acquire any `extension.*` entries.

| Operation | Closed args | Closed result | Meaning |
|---|---|---|---|
| `extension.status` | `{}` | `{enabled: bool, can_enable: bool}` | Fixed read of the extension's own persistent switch only. Works while off and after Stop. Reads no tabs, page, attention, grants or task state and creates no task. |
| `extension.enable` | `{user_gesture: true}` | `{enabled: true, can_enable: true}` | Sets only that switch on, persisting it before success; idempotent when already on. It is not a toggle and never turns anything off. |

`can_enable: true` explicitly advertises this contract, including its consent and
Stop fences. A client MUST NOT infer support from a port, a version string, an
empty success or the absence of an error. Unknown/extra args or result fields,
wrong types, and nonempty status args are `invalid_argument`. Missing
`user_gesture` is `invalid_argument`; false or nonboolean gesture is
`permission_denied`. The gesture field is a native assertion, **not proof of a
click**: the app MUST construct it only after a fresh, explicit person click in
native setup UI labelled as turning the extension on. That control MUST be
local-only (including through accessibility/app adapter tooling). A page, model,
URL handler, setup-link open, refresh, reconnect, retry, launch or status probe
MUST NOT cause enable. Native confirmation MUST be shown before the app sends
it; declining sends nothing. Enable is never retried automatically.

Turning on MUST NOT clear Stop, resume a task, restore an approval/nonce, reclaim
a tab, change site/data permissions, start attention, open a face or microphone,
or execute queued work. A fresh task with fresh ownership and approvals remains
necessary. Concurrent Stop/disconnect/policy revocation during native confirmation
MUST cancel enable. The extension MUST serialize switch writes with toolbar
clicks and Kill: a later off or Stop wins over a pending enable, which fails
`cancelled` rather than re-enabling later. Persist failures are `unavailable`, not
success. Unsupported operations return the existing `unsupported` code. Older
extensions can instead return the legacy off-state `permission_denied`; neither
that nor timeout/malformed results is support. Clients MUST keep manual toolbar
and extension-update instructions, not claim one-click success. An ambiguous
lost enable reply MUST NOT trigger another enable; refresh status or ask the
person to use the toolbar. A successful enable changes no browser pairing choice.

**Opt-in disabled diagnostics.** Native context MAY include
`disabled_reasons: true`. Only then MAY a disabled refusal add `error.reason` to
the existing `{id, error:{code, message}}` response. Without that exact true field
the response MUST remain byte-shape compatible (no reason key). No event, new
error code or guest schema field is added. `code` MUST be `permission_denied`;
`reason` and `message` MUST be exactly one of these pairs, never page text:

| reason | message |
|---|---|
| `extension_off` | `Softmax is turned off in the extension` |
| `history_off` | `history is turned off in the extension` |
| `cookies_off` | `cookies is turned off in the extension` |
| `bookmarks_off` | `bookmarks is turned off in the extension` |
| `scripts_off` | `adding scripts is turned off in the extension` |

The whole-extension off rule takes precedence over feature diagnostics. Fixed
feature reasons describe existing permission checks, not new enable operations:
`extension.enable` MUST NOT turn history, cookies, bookmarks or scripts on.
Older reason-less errors remain valid with opt-in. Unknown reasons, wrong code
or message pairs, or unsolicited reasons are invalid native envelopes. The
helper validates their shape; the requesting app checks its opt-in. Reasons are
facts for native setup UI only, never consent or control authority.

Before consuming this contract, implementations MUST test off-state admission
for every registered operation (only end/status/enable allowed), strict records,
native-versus-model/page separation, old/new client combinations, persisted
switch across restart, write failure, repeated enable, toolbar-off/Stop races,
held confirmation across Stop/disconnect/policy change, lost replies, unchanged
tab ownership and approvals, and manual fallback for absent/malformed support.
Contract publication is not extension availability: consumers MUST first verify
the accepting change is merged into coglet `main` and record its exact commit,
then qualify their own implementation. Native protocol fixtures do not qualify
real signing, installed browser behavior or a release.

### Closed browser wire types

```idl
TabId       = u64                    # 0..18446744073709551615
NavSeq      = u64                    # 0..18446744073709551615
BrowserUrl  = str(1..2048)           # Adapter enforces http/https + origin policy
BrowserRef  = str(1..32)             # Ephemeral element ref valid for current nav_seq
MilliPos    = 0..10000               # 0.0000..1.0000 viewport-relative integer milli-units
FrameId     = str                    # ^[0-9a-f]{32}$
Sha256Hex   = str                    # ^[0-9a-f]{64}$
```

### Operations

| Operation | Entry | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|---|
| `browser.tabs` | `browser.control` | read | `{}` → `{connected: bool, browser: str(0..64), tabs: [0*128 {tab_id: TabId, url: BrowserUrl, title: str(0..256), active: bool, group_id?: u64, owned: bool}]}` | Lists up to 128 tabs. By default returns ONLY owned/task-group tabs (plus the user's active tab when explicitly joined), omitting non-owned background user tabs unless the user explicitly enables broader tab visibility in Settings; always strips URL userinfo and configured query secrets. |
| `browser.open` | `browser.control` | action | `{url: BrowserUrl, tab_id?: TabId, task_label?: str(1..64)}` | Opens `url` in the task tab group (or navigates an owned `tab_id`) and returns an initial bounded snapshot. Rejects disallowed schemes/origins with `permission_denied`. |
| `browser.snapshot` | `browser.control` | action | `{tab_id: TabId, query?: str(1..128), max_nodes: 32..512}` | Returns an accessibility/DOM tree with stable ephemeral `BrowserRef` handles valid until the next navigation (`{tab_id: TabId, nav_seq: NavSeq, url: BrowserUrl, title: str(0..256), nodes: [0*512 {ref: BrowserRef, role: str(1..64), name: str(0..256), value?: str(0..1024), checked?: "true" \| "false" \| "mixed", interactive: bool, disabled: bool}], truncated: bool}`). What floats over the page comes first, up to half of the nodes. The rest keeps document order. If not everything fits, what is in view is kept first. Checkboxes, radio buttons and switches, native or ARIA, have `checked` and no `value`. A rich text editor is a `textbox` with its text in `value`. Redacts password/OTP fields unconditionally. |
| `browser.extract` | `browser.control` | action | `{tab_id: TabId, mode: "article" \| "tables" \| "links", max_bytes: 1024..65536}` | Runs host-owned isolated-world extractors to return clean text, tables, or links without guest JS execution (`{tab_id: TabId, nav_seq: NavSeq, text: str(0..65536), truncated: bool}`). |
| `browser.query` | `browser.control` | action | `{tab_id: TabId, xpath: str(1..1024), ref?: BrowserRef, columns?: [1*12 str(1..1024)], depth?: 0..8, max_nodes: 1..512}` | Evaluates one XPath 1.0 expression with the browser's own evaluator over a redacted, inert copy of the page, so neither the expression nor a condition in it can reach a credential field, a hidden form value or the query string of an address. It starts at `ref`, or at `<html>`. Returns `{tab_id: TabId, nav_seq: NavSeq, url: BrowserUrl, title: str(0..256), value?: str(0..4096), matched: 0..65536, nodes: [0*512 {ref?: BrowserRef, tag: str(1..64), depth: 0..8, text: str(0..1024), attrs: [0*24 {name: str(1..64), value: str(0..1024)}], cells?: [1*12 str(0..1024)], more?: 1..65536}], truncated: bool}`. `columns` are evaluated from each match and answered as `cells` in the same order. `depth` adds an outline of the levels below each match, where `more` counts like siblings that were left out. `value` answers an expression that gives a string, number or boolean. The copy is limited to 20,000 elements. An expression that could freeze the tab fails with `resource_exhausted`. |
| `browser.edit` | `browser.control` | action | `{tab_id: TabId, nav_seq: NavSeq, edits: [1*20 BrowserEdit]}` | Changes what the open page shows, until it reloads (ADR-0064), or on later visits too after `keep` (ADR-0066). `BrowserEdit` is `look` (`dark`, `light`, `dim`, `sepia`, `grey`, `normal`), `css` (a style sheet), `style` (declarations for parts), `text` (new text for up to 256 parts), `replace` (words everywhere, also in text that loads later), `insert` (HTML), `remove`, `move`, `copy`, `undo` (the last `steps` edits; without `steps`, all that are not kept, or the kept ones when there are no others) or `keep` (stores the edits made so far on this page as one entry, `for` this `page` or the whole `site`, under a `name`). Parts are named by `refs` or by one `xpath`, exactly one of the two. Returns `{tab_id, nav_seq, completed: 0..20, changed: 0..65536, undoable: 0..1000, stop: "done" \| "error" \| "navigated", reason?: str(1..64), snapshot}`. An edit is made whole or not at all, and the first refused one stops the rest. The extension MUST refuse: CSS that could load an address, at-rules other than `@media` and `@supports`, `pointer-events` and animations; HTML with scripts, forms, buttons, fields or frames, links to another site that the page does not have, and images that it does not show; changes to credential fields, dialogs and text editors; and every edit on a sensitive origin. After each edit it MUST compare the page's controls that submit, send, buy, delete or take a secret with how they were, and take the edit back if one is disguised, or if the last of its kind that buys, pays, authorizes or takes a secret is hidden. This check is a DOM heuristic. `browser.commit` takes no edits. |
| `browser.batch` | `browser.control` | action | `{tab_id: TabId, nav_seq: NavSeq, steps: [1*20 BrowserStep]}` | Executes up to 20 sequential non-sensitive steps (`click`, `hover`, `check`, `type`, `select`, `scroll`, `press_key`, `wait_for`, `dismiss_banner`, `hide`, `click_at`, `drag_at`, `scroll_into_view`, all coordinates in `MilliPos` `0..10000`). Enforces the host-side sensitive-effect barrier on every step (refusing sensitive/submit/file/password/cross-origin-iframe targets with `permission_denied`). Fails `conflict` if `nav_seq` is stale; stops at the first error or dialog and returns `{tab_id, nav_seq, completed: 0..20, stop: "done" \| "error" \| "dialog" \| "navigated", reason?: str(1..64), snapshot, opened?: [1*8 {tab_id: TabId, url: BrowserUrl, title: str(0..256)}], in_view?: [1*20 BrowserRef]}`. `scroll_into_view {ref}` brings one part into view, under the rules below. `type` replaces what a field or a rich text editor holds, and fails if the text is not there afterwards. `hide` stops showing the banner, ad or pop-up around `ref`, or without `ref` the ad boxes that the extension finds, with a count and locations on request ([selector-free ad hiding](#selector-free-ad-hiding)). It presses nothing and sends nothing. The part comes back when the page reloads, and a banner also when the page puts new text or controls in it. It refuses, with `permission_denied`, a `ref` that is in no banner, a part that holds the page or its menu, credential fields, payment frames known by name, dialogs that mention payment, pop-ups about a step that is hard to undo, open modal `<dialog>`s and sensitive origins. This is a DOM heuristic: a page can still name its own content as a banner. `browser.commit` does not take it. |
| `browser.screenshot` | `browser.control` | action | `{tab_id: TabId, save_artifact: bool}` | Captures the visible tab viewport into the private frame blob cache (`{frame_id: FrameId, sha256: Sha256Hex, mime: "image/jpeg" \| "image/png", width_px: 1..8192, height_px: 1..8192, expires_ms: 0..300000}`; no raw pixels on CBOR wire). |
| `browser.keep` | `browser.control` | action | `{tab_id: TabId, why: "result" \| "waiting"}` | Marks an owned tab to remain open after the coglet's turn ends. |
| `browser.close` | `browser.control` | action | `{tab_id: TabId}` | Closes an owned tab (refuses to close non-owned user tabs with `permission_denied`). |
| `browser.commit` | `browser.sensitive` | action | `{tab_id: TabId, nav_seq: NavSeq, step: BrowserSensitiveStep, summary: str(1..256)}` | Executes one sensitive final step (`BrowserStep` or `submit`, `accept_dialog`, `upload {ref, path: str(1..1024)}` confined to user-authorized paths, `download {url: BrowserUrl}`, `bookmark {url: BrowserUrl, title: str(1..96)}`, or `delete_cookies {origin: BrowserUrl, names: [1*8 str(1..128)]}`). Unconditionally displays a native host-enforced confirmation card showing `summary`, resolved action, and origin before executing (no guest waiver). Outcome result: `{tab_id: TabId, nav_seq: NavSeq, url: BrowserUrl}`. |
| `browser.kept` | `browser.control` | action | `{action: "list" \| "on" \| "off" \| "forget", id?: str(1..64)}` → `{kept: [0*200 {id: str(1..64), site: BrowserUrl, path?: str(1..512), name: str(1..80), edits: 1..1000, on: bool}]}` | Lists the edits that the person kept (ADR-0066), and switches one on or off or removes it, also in open tabs. `id` MUST be there for every action but `list`. Leaves out sites that are blocked or not permitted. The extension stores kept edits on this computer only, never from a private window, checks each one again on every page as `browser.edit` does, and switches off those of a site that becomes blocked or sensitive. |
| `browser.downloads` | `browser.control` | action | `{}` → `{downloads: [0*32 {download_id: u64, url: BrowserUrl, filename: str(0..256), state: "in_progress" \| "complete" \| "interrupted", bytes_received: u64, total_bytes?: u64, needs_person: bool}]}` | Lists up to the 32 most recent downloads this task started through `browser.commit`. Omits entries whose origin is no longer allowed. |
| `browser.bookmarks` | `browser.control` | action | `{query: str(1..128)}` → `{bookmarks: [0*50 {url: BrowserUrl, title: str(0..256)}], truncated: bool}` | Searches the person's bookmarks on allowed origins. `truncated` means more than 50 matched. |
| `browser.history` | `browser.history` | action | `{query?: str(1..128), start_ms?: 0..2^53-1, end_ms?: 0..2^53-1}` → `{visits: [0*50 {url: BrowserUrl, title: str(0..256), last_visit_ms: 0..2^53-1}], truncated: bool}` | Searches the person's history on allowed origins, newest first. Times are Unix milliseconds. Needs a native card once per task. `truncated` means there may be older matches. |
| `browser.cookies` | `browser.cookies` | action | `{origin: BrowserUrl}` → `{cookies: [0*100 {name: str(1..128), domain: str(1..254), expires_ms?: 0..2^53-1, secure: bool, http_only: bool}], truncated: bool}` | Lists one allowed origin's cookies without their values. No `expires_ms` means a session cookie. Needs a native card once per task. `truncated` means some were left out. |
| `browser.navigated` | `browser.control` | event | `{tab_id: TabId, nav_seq: NavSeq, url: BrowserUrl}` | Emitted when a watched/waiting tab reaches a new URL (enables zero-polling resume after user sign-in or checkout). |
| `browser.stopped` | `browser.control` | event | `{reason: "user_toolbar_stop" \| "extension_disconnected" \| "browser_closed"}` | Emitted when the user stops automation from the toolbar or the bridge disconnects. |

`browser.batch` results MAY include `reason` only with `stop: "error"`.
It says why the step after `completed` stopped and MUST be a fixed code,
never page text: `conflict` (the part is no longer on the page),
`permission_denied`, `invalid_argument`, `not_found`, `deadline_exceeded`,
`unsupported`, `unavailable` or `internal`. Older extensions omit it;
results without it remain valid.

### Named own-page changes and targeted undo

This additive contract extends `browser.edit` and every response containing a
`browser-snapshot-result`. It changes no permission, protected-control,
redaction, sensitive-origin, task ownership or native consent rule above.

- Every successful, non-no-op reversible `BrowserEdit` (`look`, `css`, `style`,
  `text`, `replace`, `insert`, `remove`, `move`, `copy`) creates one change, even
  without a label. Each accepts optional `label: BrowserEditLabel`. `undo` and
  `keep` create no change. A label is 1..64 ASCII characters matching
  `^[A-Za-z0-9][A-Za-z0-9 _-]{0,63}$`, compared exactly, case-sensitively,
  without trimming. Duplicate labels are allowed. Labels are short task-authored
  descriptions, never copied from page text, field values, URLs, selections,
  credentials or personal data. Adapters MUST NOT derive labels from the page,
  enrich them, or include page data in error reasons; labels are untrusted plain
  text, never markup. Grammar validation is not a privacy classifier: callers
  MUST obey this non-disclosure rule even for syntactically valid labels.
- The adapter allocates `BrowserChangeId`: 32 lowercase hex characters,
  opaque, not derived from content and never reused in a task. An ID is scoped
  to the task, owned tab and current document (`nav_seq`); it is neither a
  BrowserRef nor a kept-entry ID, nor a grant to another task's edits.
- Supporting adapters MUST return `changes: [0*1000 {id: BrowserChangeId,
  label?: BrowserEditLabel}]` in snapshots (including initial and post-edit
  snapshots), oldest first. These are all currently applied, reversible changes
  belonging to this task in this document, including kept changes currently
  applied here. No page mutations by the person, site or other task are listed.
  IDs are unique within the list. No DOM content, inverse operations, selectors
  or dependency graph is exposed. Query/node truncation MUST NOT truncate this
  list. `changes: []` means none; absence means an older adapter with unknown
  support, not an empty history. Refuse a new change at 1000 with
  `stop: "error", reason: "resource_exhausted"` rather than evicting history.
- Targeted undo is exactly `{kind: "undo", change_id: BrowserChangeId}` or
  `{kind: "undo", label: BrowserEditLabel}`. Targets are mutually exclusive
  with each other and with `steps`. Malformed values/extra fields fail
  `invalid_argument` without an effect. Resolve only against the current own
  `changes` list: zero matches (including removed, foreign or prior-document
  IDs) fails `not_found`, multiple label matches fails `ambiguous_target`.
  These fixed reasons MUST NOT disclose whether another task has the target.
  A stale request `nav_seq` fails `conflict` before resolution; it cannot undo
  anything in the new document.
- Undo removes only the selected change and its list entry; all independent
  later changes remain in place with the same IDs/labels and order. If any
  later applied edit depends on it, refuse `dependent_change` atomically.
  Dependence includes reading/writing the same edited state, using a node it
  created, moved or removed, or relying on its ancestor/order/style/replacement
  rule. If independence or safe restoration cannot be established (including
  intervening page/person mutations), refuse `conflict` atomically. Do not
  replay later edits, cascade undo, or modify unrelated page state to make it
  work. Check existing protected-control barriers before restoring anything;
  refusal leaves DOM, list and kept entries unchanged. These are per-edit
  atomic guarantees: earlier completed edits in the same request remain, and
  the first refusal stops subsequent edits, as before.
- Existing `{kind: "undo", steps?: 1..1000}` retains its existing selection
  semantics: last `steps` edits, or all unkept edits (kept ones if none are
  unkept) when absent. Undoing a kept change affects this document only; it
  does not delete or disable the stored kept entry. `keep` retains IDs in the
  current document. Reload/full navigation clears this document's list and
  dependencies, invalidates IDs and advances `nav_seq`, even for the same URL.
  Reapplied kept edits receive fresh IDs and their original safe labels, after
  the existing per-page safety checks. Closing, ownership loss or task end
  clears access to the list; same-document navigation retains it only while
  the adapter retains the document and `nav_seq`.

**Consumer synchronization:** `spec/messages/browser.cddl` is authoritative;
`spec/tests/build_companion.py` generates `browser.schema.json`,
`spec/fixtures/browser/cases.json` and `spec/catalogs/browser.catalog.v1.{json,sha256}`.
`codegen/run` updates registered language bindings and catalog assets. Consumers
must synchronize the schema, catalog bytes and pin together from one verified
merged commit, then qualify lifecycle/dependency cases against their actual
adapter. Do not enable targeted undo on an older adapter or infer support from
success of legacy undo. Older requests and snapshots remain valid; callers
must tolerate the optional snapshot field and only send new variants after
consumer synchronization. This contract neither implements nor releases an adapter.

### Selector-free ad hiding

`browser.batch` step `{kind: "hide"}` (without `ref`) hides the ad boxes that the
isolated-world executor finds on the current page. The caller MUST NOT guess
selectors and cannot supply XPath, CSS, script, text or a URL. `{kind: "hide",
report: true}` does the same and asks for a count and locations. `report` takes
no `ref`; `hide {ref}` is unchanged. Nothing here authorizes arbitrary hiding.

- The executor MUST use fixed local ad-identification rules, not page
  instructions or model-supplied rules, and MUST leave ambiguous candidates
  alone. Only visible ad boxes in the current viewport qualify. It MUST NOT
  inspect cross-origin frame contents or make a network lookup; the frame box
  itself may qualify from what the outer page shows about it.
- Grants, Stop, task ownership, `nav_seq`, origin checks, redaction, the
  sensitive-effect barrier and every refusal that `hide` already has apply,
  before discovery and again before the page changes. A candidate that is or
  holds a protected control, a consent or security warning, or a password,
  passkey, OTP or file field MUST be left alone and not counted. Discovery
  grants no reading of values, no clicks, no submissions, no consent and no
  extra permission. As for `browser.edit`, the executor MUST compare protected
  controls before and after the change, and roll the whole step back if a
  control is disguised or hidden. A refusal leaves no undo entry or report.
- One step hides at most 256 boxes, all or none. When more qualify it takes the
  first 256 in a deterministic order. `count` is the number this step newly hid,
  never an estimate of the ads on the page; already hidden boxes do not count.
- Finding nothing is success: the step completes, its report has `count: 0`,
  empty `locations` and `truncated: false`, and it adds no undo entry. A step
  that cannot discover, or that is refused, is an error, never zero-found.
- Only a batch with a `report` step may get `ads` in its result, and it MUST get
  one `BrowserAdReport` for each such completed step: `step` (the zero-based
  batch index), `count: 0..256`, `locations: [0*32 BrowserAdLocation]` and
  `truncated: bool`, in step order. A failed step has no report; earlier reports
  survive a later error. After a navigation `ads` is absent.
- A location is the clipped viewport-relative rectangle of a box just before it
  was hidden, in ten-thousandths: `x_milli`, `y_milli` in `0..10000`,
  `width_milli`, `height_milli` in `1..10000`, with `x_milli + width_milli <=
  10000` and likewise for y. It holds no selector, ref, text, URL or identifier.
  `locations` lists the first `min(count, 32)` boxes in discovery order, and
  `truncated` is true exactly when `count > 32`.
- Every selector-free hide that hid something is exactly one page change on the
  `browser.edit` undo stack, however many boxes it hid. `{kind: "undo", steps:
  1}` right after it restores every box of that step, without undoing earlier
  edits. `undo` without `steps` includes it like any change that is not kept.
  `keep` MUST NOT store it, and nothing hides ads on later visits.

This adds to a product contract, not to frozen `spec-v0`. Old requests and
results are unchanged, and a caller that does not send `report` never gets the
new field. A result without `ads` is not a count, and not zero-found. An
executor without `report` refuses the step, which is a failure to say, not a
reason to guess selectors. The catalog and its SHA-256 pin MUST be updated
together in every consumer that validates them before a caller sends `report`.

**`scroll_into_view`** takes exactly one `ref` from a snapshot or query of this
page. It takes no text, XPath or offset, so it never chooses between several
parts. A caller that finds no part, or more than one that fits the request, MUST
say so and MUST NOT guess one or act on another control instead.

1. It only changes scroll positions: of the page, of the boxes around the part
   and of the frames that hold it. It presses, focuses, ticks and sends nothing.
   `scroll` with `dy_px` is unchanged.
2. It fails with `conflict` if the part is no longer on the page, `not_found` if
   the part is not rendered, and `unavailable` if scrolling can't make it show,
   for example because it is clipped or covered. It never scrolls to another
   part instead.
3. It completes only after the extension has checked that at least part of the
   target shows in the viewport and nothing covers it there.
4. When the batch returns, `in_view` lists the `ref` of every completed
   `scroll_into_view` step whose target still passes that check, as sent in the
   request. It is absent when there is none, and after a navigation. A caller
   MUST report a part as shown only if its `ref` is listed: `completed`,
   `stop: "done"` and the snapshot alone don't show it.
5. Stop, task ownership, `nav_seq` and navigation fencing apply as to every step.
   `browser.commit` does not take it.

Only a batch with this step may get `in_view` in its result. An extension without
the step refuses it, which is a failure to report, not a reason to use `scroll`
and claim the part is shown.

`browser.edit` MAY return `reason: "hiding_rule_matched_nothing"` with
`stop: "done"`: the edits ran, but a rule that hides (`display:none`,
`visibility:hidden` or `collapse`, `content-visibility:hidden`, `opacity:0`)
matched no part of the page. `changed` still counts what other rules matched.
The thing that should go is still there: inspect how the page is built and
name the right part rather than treating other changes as proof it was hidden.

> **Catalog alignment note:** PR #286's initial `browser.catalog.v1.json` and
> `spec/messages/browser.cddl` (generated from draft 1) still contain
> `browser.eval` under `browser.control` and `confirm_mode: "person" | "preapproved"`
> on `browser.commit`. Before S4 qualification, `browser.catalog.v1.json` (and
> its `.sha256` pin + `spec/fixtures/browser/cases.json`) MUST be updated to
> remove arbitrary-JS `browser.eval` from `browser.control` and remove
> `confirm_mode` (specifically `"preapproved"`) from `browser.commit`.

---

## 2. Generic MCP and Composio SaaS adapter (`mcp.bridge` / `mcp.write`)

### Architecture and trust boundary

Formalizes the MCP and Composio design in
[Secrets and adapters](../../docs/cogent-design/secrets.md#the-mcp-adapter) for
`apps/softmax-mac` and hosted hubs via a single helper process
(`Contents/Helpers/SoftmaxMCPHost`):

- **Authenticated Unix domain socket (`0600`, no TCP loopback):**
  `SoftmaxMCPHost` speaks the Coglet adapter protocol to `cogletd` over a
  private `0600` Unix domain socket in `0700`
  `~/Library/Application Support/Softmax/run/` authenticated via peer UID
  (`LOCAL_PEERCRED`), code-signing Team ID / audit token
  (`SecCodeCopyGuestWithAttributes`), and a per-session 256-bit random bearer
  token. Local user-allowlisted stdio MCP servers are supervised directly over
  stdio pipes (or private `0600` UDS when an MCP server uses socket transport) —
  `SoftmaxMCPHost` MUST NOT expose an unauthenticated or `127.0.0.1` TCP
  loopback proxy.
- **Unified backend:**
  - **Managed Composio MCP:** Connects user-authorized SaaS toolkits (Gmail,
    Google Calendar, Google Docs, Google Tasks, Outlook, Microsoft Teams,
    Linear, Jira, ClickUp, HubSpot, Dropbox, Salesforce, etc.) through one
    vault-leased Composio session without storing individual SaaS OAuth tokens
    in coglets.
  - **Local stdio MCP supervisor:** Spawns user-allowlisted local stdio MCP
    servers on demand. The allowlist is edited ONLY by the user through
    `Softmax.app` Settings (never writable by coglets or remote peers), pins
    each entry by executable path, explicit argument list, and SHA-256
    binary/config fingerprint, spawns children with an env-scrubbed environment
    (no inherited ambient secrets — only explicitly configured non-secret vars
    plus vault-leased secrets scoped to that server), restarts cleanly on
    config-fingerprint changes, and reaps idle child servers (default idle
    expiry 300 s) and all children on exit.
- **Closed ADR-0022 catalog + adapter-side host-classified tool manifest:**
  - The ADR-0022 `mcp.catalog.v1.json` artifact fixes the exact **five closed
    Coglet operations** (`mcp.catalog`, `mcp.accounts`, `mcp.call`,
    `mcp.write_call`, `mcp.catalog_changed`) across two entries (`mcp.bridge`
    and `mcp.write`). Dynamic MCP server discovery NEVER mutates Coglet
    catalogs, adds Coglet operations, or alters per-operation Coglet grants;
    per-tool `effect` and `approval` are strictly **adapter-side policy**
    enforced inside the single `mcp.call` / `mcp.write_call` bindings.
  - Inside `SoftmaxMCPHost`, every callable tool is governed by a **host-owned,
    `schema_sha256`-pinned per-server tool manifest**: signed bundle manifests
    inside `Softmax.app/Contents/Resources/` for reviewed Composio toolkits, and
    user-reviewed local server pins persisted in `0600`
    `~/Library/Application Support/Softmax/mcp-pins.json` (never writable by
    coglets or MCP servers).
  - **Never trust self-declared server classification:** MCP server hints
    (such as `readOnlyHint` or `destructiveHint`) MUST NOT be trusted to
    classify a tool as `"read"` or `"approval: none"`. Only the host-owned
    reviewed manifest may mark a `(server, tool, schema_sha256)` entry as
    `effect: "read"`.
  - **Fail-closed default on unknown or changed tools:** Any tool absent from
    the pinned manifest — or whose JSON Schema digest `schema_sha256` changes
    when a server updates — is **blocked by default** (`permission_denied`)
    until explicitly reviewed; unreviewed tools NEVER execute as `"read"`.
- **Two-tier approval (no `"kernel"` approval or policy waiver):**
  - `approval` has only two values: `"none"` and `"person"`.
  - Host-classified read and local-only draft tools (`GMAIL_CREATE_EMAIL_DRAFT`,
    etc.) belong to `mcp.bridge` (`effect: "read"`, `approval: "none"` once
    `mcp.bridge` is granted). `mcp.call` MUST reject any `"write"` or unpinned
    tool with `permission_denied`.
  - External or irreversible mutations (`send`, `post`, `delete`, `archive`,
    `spend`, `share`) belong to `mcp.write` (`effect: "write"`) and
    **unconditionally** require per-invocation `approval: "person"` (non-
    persistent in v1) — `SoftmaxMCPHost` displays a native confirmation card
    naming `server`, `account`, `tool`, `summary`, and a scrubbed argument
    preview before dispatch. Undefined `"kernel"` approval and policy-elevation
    waivers are disallowed.
- **Multi-account disambiguation:** When a user has connected multiple accounts
  for one toolkit (e.g. personal Gmail and work Gmail), every `mcp.call` /
  `mcp.write_call` MUST explicitly name `account`. Omitting `account` fails
  with `invalid_argument` listing the available non-secret account labels/IDs
  (never guessing silently).
- **Closed argument transport, replay & mandatory secret scrubbing:** Tool
  arguments and results travel as bounded JSON text (`args_json` / `result_json`,
  capped at 65,536 UTF-8 bytes, never open CBOR `ProfileMap`) interpreted solely
  by `SoftmaxMCPHost` after validating `args_json` against the tool's pinned
  JSON Schema (`schema_sha256`) before dispatch. During deterministic replay, the
  runtime consumes the journaled `action.outcome` (`result_json`) without
  re-invoking any external MCP server. Before emitting any `action.outcome` or
  event, `SoftmaxMCPHost` MUST scrub all currently leased secret values and
  OAuth bearer strings from stdout, stderr, and structured tool results.

### Closed MCP wire types

```idl
McpServer   = str(1..64)
McpTool     = str(1..128)
McpAccount  = str(1..128)
McpRevision = u64                    # 0..18446744073709551615
McpCursor   = str(1..512)
```

### Operations

| Operation | Entry | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|---|
| `mcp.catalog` | `mcp.bridge` | read | `{server?: McpServer, cursor?: McpCursor, limit: 1..64}` | Returns host-pinned tools (`{revision: McpRevision, tools: [0*64 {server: McpServer, tool: McpTool, effect: "read" \| "write", approval: "none" \| "person", accounts: [0*16 McpAccount], schema_sha256: Sha256Hex}], next_cursor?: McpCursor}`). |
| `mcp.accounts` | `mcp.bridge` | read | `{}` → `{servers: [0*64 {server: McpServer, kind: "composio" \| "local_stdio" \| "remote_http", status: "connected" \| "unreachable" \| "unconfigured", accounts: [0*16 {id: McpAccount, label: str(0..128)}]}]}` | Honest connection status; never claims an unreachable connected app is disconnected. |
| `mcp.call` | `mcp.bridge` | action | `{server: McpServer, tool: McpTool, account?: McpAccount, args_json: str(2..65536)}` | Invokes a host-classified `"read"` tool whose `schema_sha256` matches the pinned manifest; rejects `"write"` or unpinned tools with `permission_denied`. Outcome result: `{is_error: bool, result_json: str(0..65536)}`; overflow fails `resource_exhausted`, execution expiry fails `deadline_exceeded`. |
| `mcp.write_call` | `mcp.write` | action | `{server: McpServer, tool: McpTool, account?: McpAccount, args_json: str(2..65536), summary: str(1..256)}` | Invokes a pinned `"write"` tool; unconditionally blocks on a native `"person"` confirmation card before dispatch. Outcome result: `{is_error: bool, result_json: str(0..65536)}`. |
| `mcp.catalog_changed` | `mcp.bridge` | event | `{server: McpServer, revision: McpRevision, added_reads: 0..4096, added_writes: 0..4096}` | Emitted when an MCP server's tool list or schema digests change; newly added or modified tools stay blocked (`permission_denied`) until reviewed and pinned in the host manifest. |

> **Catalog alignment note:** PR #286's initial `mcp.catalog.v1.json` and
> `spec/messages/mcp.cddl` already enforce closed `args_json`/`result_json`
> strings (no open `ProfileMap`), but retain `"kernel"` in
> `mcp-tool-info.approval` from draft 1. Before S4 qualification,
> `mcp.catalog.v1.json` (and its `.sha256` pin + `spec/fixtures/mcp/cases.json`)
> MUST remove `"kernel"` so `approval` is strictly `"none" | "person"`.

---

## 3. Supervised macOS automation (`macos.automation` / `macos.step`)

### Action hierarchy (normative)

When acting on macOS apps outside Softmax itself, coglets and runtime policy
MUST follow this strict order of preference:

1. **Structured adapter first:** Native app Coglet adapter (e.g. Blender add-on,
   [ADR-0030](../../docs/adr/0030-softmax-app-surface.md) `softmax.app`),
   `browser.*` for websites, or `mcp.*` for connected SaaS apps.
S5b availability note: `kind: "shortcut"` remains a valid wire request but is
currently refused with `permission_denied` before process execution, including
previously user-allowlisted names. Support is deferred until immutable workflow
and effect review can enforce every exclusion below. Name enrollment alone is
not effect/target authorization; no local trust exception waives self-control or
System Events refusal. The Shortcuts enrollment UI is disabled in this slice.

2. **Allowlist-only app scripting second (`macos.script`):** Executes ONLY
   explicitly allowlisted macOS Shortcuts by exact name (`shortcuts run`) or
   host-reviewed, digest-pinned parameterized AppleScript templates targeting an
   explicitly allowlisted bundle ID, governed by macOS per-app Automation TCC.
   **Arbitrary guest-authored AppleScript text is forbidden:** regex or string
   pattern-blocking of `System Events` or `do shell script` is trivially
   bypassable in AppleScript (via `run script`, string concatenation, bundle-ID
   targeting, or raw AppleEvent codes) and MUST NOT be used as the security
   boundary. Scripting `System Events` or invoking `cliclick` is strictly
   forbidden.
3. **Supervised single-step GUI action last (`macos.step`):** Only for steps
   that no structured adapter or allowlisted script can perform (e.g. a native
   dialog or legacy app window).

### Operations and safety invariants

- **Exclusive resource:** `macos.gui` (declared on entry `macos.step` and
  required ONLY by `macos.step`; NOT required by `macos.apps`, `macos.script`,
  or `macos.interrupted`). Only one coglet may drive the desktop
  pointer/keyboard at a time.
- **Self-target exclusion (Team ID + bundle-ID prefix + PID):** Both
  `macos.step` and `macos.script` MUST resolve the target process's PID, bundle
  identifier, and code-signing identity (`SecCodeCopyGuestWithAttributes` /
  `kSecCodeInfoTeamIdentifier`) and reject with `permission_denied` if ANY of
  the following match:
  1. Target PID is Softmax's own process or any bundled helper under
     `Softmax.app/Contents/Helpers/`.
  2. Target bundle ID starts with `com.softmax.` (case-insensitive, covering
     release, dev, beta, and helper bundles).
  3. Target binary is signed by Softmax's Apple Developer Team ID with a Softmax
     app/helper signing identifier.
  Self-control of Softmax goes exclusively through
  [ADR-0030](../../docs/adr/0030-softmax-app-surface.md).
- **Strictly one explicit confirmation per `macos.step` (no session waiver):**
  Every single `macos.step` call displays a compact non-blocking consent card
  (e.g. in the Face/Notch surface) stating the target app, the exact UI step,
  and why it is needed, and executes ONLY after explicit user approval for that
  individual step. There is NO multi-step "session" auto-approval waiver.
- **Secure text-field refusal:** `macos.step` MUST inspect the target
  Accessibility element (`AXUIElementCopyElementAtPosition` / focused element)
  and reject `AXSecureTextField` and password/keychain prompts with
  `permission_denied`.
- **Hardware `Escape` kill switch:** While `macos.step` is executing, the
  adapter listens on a `CGEventTap` for `Escape`. Pressing `Escape` immediately
  aborts pointer/keyboard synthesis, releases all held modifier keys, cancels
  the action with `cancelled`, and emits `macos.interrupted`.

### Closed macOS wire types

```idl
BundleId   = str(1..256)
TemplateId = str(1..128)             # Host-reviewed pinned AppleScript template ID
ActionId   = str                     # ^[0-9a-f]{32}$
DisplayId  = u64                     # 0..18446744073709551615
MilliPos   = 0..10000                # Display-relative integer milli-units
```

| Operation | Entry | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|---|
| `macos.apps` | `macos.automation` | read | `{}` → `{apps: [0*512 {bundle_id: BundleId, name: str(0..256), running: bool, has_adapter: bool, supports_scripting: bool}]}` | Lists installed/running apps so Face can offer to connect native adapters ("I see you have Blender…") or select the right surface. |
| `macos.script` | `macos.automation` | action | `{kind: "applescript", target_bundle_id: BundleId, template_id: TemplateId, args?: [0*16 str(0..1024)]}` \| `{kind: "shortcut", shortcut_name: str(1..256), args?: [0*16 str(0..1024)]}` | Runs ONLY one host-reviewed allowlisted AppleScript template or user-allowlisted Shortcut (30 s hard execution deadline; expiry fails `deadline_exceeded`). Rejects non-allowlisted templates/shortcuts, Softmax self-targets (Team ID / `com.softmax.` prefix / PID), and `com.apple.systemevents` with `permission_denied`. Outcome result: `{exit_status: 0..255, output: str(0..65536), truncated: bool}`. |
| `macos.step` | `macos.step` | action | Discriminated closed union over `kind`: `click` / `double_click` `{target_bundle_id, description, display_id, x_milli, y_milli}`; `type` `{target_bundle_id, description, text: str(1..1024)}`; `key_chord` `{target_bundle_id, description, chord: str(1..64)}`; `scroll` `{target_bundle_id, description, display_id, x_milli, y_milli, delta_milli: -10000..10000}`; `drag` `{target_bundle_id, description, display_id, x_milli, y_milli, to_x_milli, to_y_milli}` (`description: str(1..256)`, coords in `MilliPos` `0..10000`) | Requires exclusive resource `macos.gui`. Performs ONE individually user-confirmed GUI step while the user watches. Rejects Softmax self-targets (Team ID / `com.softmax.` prefix / PID) and `AXSecureTextField` with `permission_denied`. |
| `macos.interrupted` | `macos.step` | event | `{action_id: ActionId, reason: "user_escape" \| "focus_lost" \| "tcc_revoked" \| "kill"}` | Emitted immediately when a supervised step is aborted by the user or OS. |

> **Catalog alignment note:** PR #286's initial `macos.catalog.v1.json` and
> `spec/messages/macos.cddl` already enforce the closed `macos-step-args` union,
> `0..10000` milli coordinates, and exclusive resource `macos.gui` on
> `macos.step` only, but retain free-form `script: tstr .size (1..8192)` on the
> `applescript` arm of `macos-script` from draft 1. Before S5 qualification,
> `macos.catalog.v1.json` (and its `.sha256` pin + `spec/fixtures/macos/cases.json`)
> MUST replace `script` with allowlisted `template_id: tstr .size (1..128)`.
