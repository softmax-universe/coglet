# Browser, MCP/SaaS, and supervised macOS capabilities (proposed)

> **Names on this page.** The prose says *adapter* and *router* ([ADR-0020](../../docs/adr/0020-vocabulary.md)). Identifiers, file names and wire names still say `surface` and `hub` until the rename lands; they mean the same things. The runtime's own dispatcher is called the *event router*.

Decision: [ADR-0049](../../docs/adr/0049-softmax-mac-companion-adapters.md).
Imports [common conventions](../conventions.md), [adapter protocol](../surface-protocol.md),
and [Secrets and adapters](../../docs/cogent-design/secrets.md).
`MUST`, `MUST NOT`, and `SHOULD` have their RFC 2119 meanings.
All operations obey the two-component `capability-name` grammar and core
deterministic CBOR profile, and are provisioned through
[ADR-0022](../../docs/adr/0022-embedded-product-catalogs.md) trusted product
extension catalogs. Frozen `spec-v0` files remain unchanged.

---

## 1. Signed-in Chromium browser adapter (`browser.control` / `browser.sensitive`)

### Architecture and trust boundary

Instead of launching an unauthenticated headless browser, Softmax pairs a
signed Chromium extension (supporting Chrome, Arc, Brave, Edge, and Vivaldi)
with a bundled native messaging helper (`Contents/Helpers/SoftmaxBrowserHost`)
communicating with the runtime over an authenticated `127.0.0.1` loopback
channel bound to a per-session bearer token stored in memory only.

- **Two capability entries:**
  - `browser.control`: tab management, navigation, DOM/accessibility snapshots,
    text/table extraction, screenshots, non-destructive form filling, and
    scrolling.
  - `browser.sensitive`: separate grant required for irreversible or
    authenticated external side effects — submitting forms that send, post,
    purchase, book, delete, or transfer funds, accepting destructive page
    dialogs, or uploading local files.
- **Task tab groups:** Every agent-opened tab (`browser.open`) MUST be placed
  into a named Chromium tab group scoped to the coglet's task beside the user's
  active tab so the user can observe all agent work live. When a task ends, the
  adapter closes every task tab that was not explicitly retained via
  `browser.keep`.
- **Acting on the user's current tab:** When a coglet acts on the user's
  already-open tab (`current: true`), the adapter joins that tab to the task
  group while working, returns it on completion, and MUST NOT close it.
- **No credential exfiltration:** The extension MUST NEVER read or emit values
  from `input[type="password"]`, passkey prompts, or 2FA/OTP dialogs into
  snapshots, extractions, or JS return values. When sign-in or 2FA is needed,
  the coglet keeps the tab with `why: "waiting"` and asks the user to type the
  credential directly.
- **Origin policy & toolbar kill switch:** The adapter enforces an explicit
  per-origin allow/deny list (default-denying `chrome://`, `chrome-extension://`,
  `file://`, and user-blocked banking/auth origins). Clicking **Stop** in the
  extension toolbar immediately cancels every in-flight browser action, closes
  agent-side control for the active turn, and emits `browser.stopped` (adapter
  `Kill` semantics).

### Operations

| Operation | Entry | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|---|
| `browser.tabs` | `browser.control` | read | `{}` → `{connected: bool, browser: str, tabs: [{tab_id, url, title, active, group_id?, owned}]}` | Lists up to 128 tabs (URLs ≤2048 bytes, titles ≤256 bytes; strips URL userinfo/query secrets where configured). |
| `browser.open` | `browser.control` | action | `{url: str(1..2048), tab_id?: u64, task_label?: str(1..64)}` | Opens `url` in the task tab group (or navigates an owned `tab_id`) and returns an initial bounded snapshot. Rejects disallowed schemes/origins with `permission_denied`. |
| `browser.snapshot` | `browser.control` | action | `{tab_id: u64, query?: str(1..128), max_nodes: 32..512}` | Returns an accessibility/DOM tree with stable ephemeral element `ref` handles valid until the next navigation (`{tab_id, nav_seq, url, title, nodes: [{ref, role, name, value?, interactive, disabled}], truncated}`). Redacts password fields unconditionally. |
| `browser.extract` | `browser.control` | action | `{tab_id: u64, mode: "article" \| "tables" \| "links", max_bytes: 1024..65536}` | Extracts clean text/tables without building a full interactive ref tree. |
| `browser.batch` | `browser.control` | action | `{tab_id: u64, nav_seq: u64, steps: [BrowserStep] (1..20)}` | Executes up to 20 sequential non-sensitive steps (`click`, `type`, `select`, `check`, `hover`, `scroll`, `press_key`, `wait_for`, `dismiss_banner`, `click_at`, `drag_at`) in one round-trip. Fails `conflict` if `nav_seq` is stale; stops at the first error or dialog and returns partial progress + updated snapshot delta. |
| `browser.eval` | `browser.control` | action | `{tab_id: u64, script: str(1..8192), read_only: true}` | Runs a bounded read-only extraction script (500 ms timeout, max 32,768 UTF-8 bytes JSON-compatible return) for long tables/lists. Forbidden from reading cookies, `localStorage` auth tokens, or password inputs. |
| `browser.screenshot` | `browser.control` | action | `{tab_id: u64, save_artifact: bool}` | Captures the visible tab viewport into the private frame blob cache (same handle/SHA-256 contract as `screen.capture`; no raw pixels on CBOR wire). |
| `browser.keep` | `browser.control` | action | `{tab_id: u64, why: "result" \| "waiting"}` | Marks an owned tab to remain open after the coglet's turn ends. |
| `browser.close` | `browser.control` | action | `{tab_id: u64}` | Closes an owned tab (refuses to close non-owned user tabs with `permission_denied`). |
| `browser.commit` | `browser.sensitive` | action | `{tab_id: u64, nav_seq: u64, step: BrowserStep, summary: str(1..256), confirm_mode: "person" \| "preapproved"}` | Executes a sensitive final step (submit/send/post/buy/delete/dialog-accept/file-upload). When `confirm_mode="person"`, Softmax displays a native confirmation card showing `summary` and the target origin before executing. |
| `browser.navigated` | `browser.control` | event | `{tab_id, nav_seq, url}` | Emitted when a watched/waiting tab reaches a new URL (enables zero-polling resume after user sign-in or checkout). |
| `browser.stopped` | `browser.control` | event | `{reason: "user_toolbar_stop" \| "extension_disconnected" \| "browser_closed"}` | Emitted when the user stops automation from the toolbar or the bridge disconnects. |

---

## 2. Generic MCP and Composio SaaS adapter (`mcp.bridge` / `mcp.write`)

### Architecture and trust boundary

Formalizes the MCP and Composio design in
[Secrets and adapters](../../docs/cogent-design/secrets.md#the-mcp-adapter) for
`apps/softmax-mac` and hosted hubs via a single helper process
(`Contents/Helpers/SoftmaxMCPHost`):

- **Unified backend:**
  - **Managed Composio MCP:** Connects user-authorized SaaS toolkits (Gmail,
    Google Calendar, Google Docs, Google Tasks, Outlook, Microsoft Teams,
    Linear, Jira, ClickUp, HubSpot, Dropbox, Salesforce, etc.) through one
    vault-leased Composio session without storing individual SaaS OAuth tokens
    in coglets.
  - **Local stdio-to-HTTP MCP proxy:** Spawns allowlisted local stdio MCP
    servers on demand, exposes them over an authenticated `127.0.0.1` loopback
    endpoint, tracks server config fingerprints for safe restarts, and reaps
    idle child servers (default idle timeout 300 s) and all children on exit.
- **Per-tool catalog & approval tiers:** Each discovered MCP/Composio tool is
  published into the adapter catalog with `effect: "read" | "write"` and
  `approval: "none" | "person" | "kernel"`.
  - Read tools and local-only drafts (`GMAIL_CREATE_EMAIL_DRAFT`, etc.) belong
    to `mcp.bridge` (`approval: "none"` once granted).
  - External/irreversible mutations (`send`, `post`, `delete`, `archive`,
    `spend`, `share`) belong to `mcp.write` and default to `approval: "person"`
    unless explicitly elevated by policy.
- **Multi-account disambiguation:** When a user has connected multiple accounts
  for one toolkit (e.g. personal Gmail and work Gmail), every `mcp.call` /
  `mcp.write_call` MUST explicitly name `account`. Omitting `account` fails
  with `invalid_argument` listing the available non-secret account labels/IDs
  (never guessing silently).
- **Mandatory secret scrubbing:** Before emitting any `action.outcome` or event,
  the adapter MUST scrub all currently leased secret values and OAuth bearer
  strings from stdout, stderr, and structured tool results.

### Operations

| Operation | Entry | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|---|
| `mcp.catalog` | `mcp.bridge` | read | `{server?: str, cursor?: str, limit: 1..64}` | Returns pinned discovered tools (`{revision, tools: [{server, tool, effect, approval, accounts: [str], schema_sha256}], next_cursor?}`). |
| `mcp.accounts` | `mcp.bridge` | read | `{}` → `{servers: [{server, kind: "composio" \| "local_stdio" \| "remote_http", status: "connected" \| "unreachable" \| "unconfigured", accounts: [{id, label}]}]}` | Honest connection status; never claims an unreachable connected app is disconnected. |
| `mcp.call` | `mcp.bridge` | action | `{server: str(1..64), tool: str(1..128), account?: str(1..128), args: ProfileMap}` | Invokes a granted read/draft tool. Output capped at 65,536 UTF-8 bytes; overflow fails `resource_exhausted` (caller narrows query/pagination). |
| `mcp.write_call` | `mcp.write` | action | `{server: str(1..64), tool: str(1..128), account?: str(1..128), args: ProfileMap, summary: str(1..256)}` | Invokes a granted external-write tool; blocks on `person` consent card when tool `approval="person"`. |
| `mcp.catalog_changed` | `mcp.bridge` | event | `{server, revision, added_reads: u64, added_writes: u64}` | Emitted when an MCP server's tool list changes; newly added or modified write tools require fresh grant approval before execution. |

---

## 3. Supervised macOS automation (`macos.automation` / `macos.step`)

### Action hierarchy (normative)

When acting on macOS apps outside Softmax itself, coglets and runtime policy
MUST follow this strict order of preference:

1. **Structured adapter first:** Native app Coglet adapter (e.g. Blender add-on,
   [ADR-0030](../../docs/adr/0030-softmax-app-surface.md) `softmax.app`),
   `browser.*` for websites, or `mcp.*` for connected SaaS apps.
2. **App-native scripting second (`macos.script`):** Allowlisted AppleScript
   dictionaries (`osascript` targeting an explicit bundle ID) or macOS
   Shortcuts (`shortcuts run`), governed by macOS per-app Automation TCC.
   Scripting `System Events` keystrokes/clicks or invoking `cliclick` through
   `macos.script` is **strictly forbidden** and MUST be rejected by the adapter.
3. **Supervised single-step GUI action last (`macos.step`):** Only for steps
   that no structured adapter or app scripting interface can perform (e.g. a
   native dialog or legacy app window).

### Operations and safety invariants

- **Exclusive resource:** `macos.gui` (required by `macos.step`). Only one
  coglet may drive the desktop pointer/keyboard at a time.
- **Never for `Softmax.app`:** `macos.step` MUST reject any target belonging to
  `com.softmax.app` with `permission_denied`; self-control of Softmax goes
  exclusively through [ADR-0030](../../docs/adr/0030-softmax-app-surface.md).
- **One step per call with visible consent:** Each `macos.step` displays a
  compact non-blocking consent card (e.g. in the Face/Notch surface) stating
  the target app, the exact UI step, and why it is needed. The step executes
  only after explicit user approval (or within a short, visually indicated
  user-approved single-task session).
- **Hardware `Escape` kill switch:** While `macos.step` is executing, the
  adapter listens on a `CGEventTap` for `Escape`. Pressing `Escape` immediately
  aborts pointer/keyboard synthesis, releases all held modifier keys, cancels
  the action with `cancelled`, and emits `macos.interrupted`.

| Operation | Entry | Direction | Args / Payload | Semantics & bounds |
|---|---|---|---|---|
| `macos.apps` | `macos.automation` | read | `{}` → `{apps: [{bundle_id, name, running, has_adapter: bool, supports_scripting: bool}]}` | Lists installed/running apps so Face can offer to connect native adapters ("I see you have Blender…") or select the right surface. |
| `macos.script` | `macos.automation` | action | `{kind: "applescript" \| "shortcut", target_bundle_id?: str, shortcut_name?: str, script?: str(1..8192), args?: [str]}` | Runs one allowlisted app-native script or Shortcut (30 s hard timeout). Rejects `System Events` GUI scripting patterns and `do shell script` by default. |
| `macos.step` | `macos.step` | action | `{target_bundle_id: str, description: str(1..256), kind: "click" \| "double_click" \| "type" \| "key_chord" \| "scroll" \| "drag", display_id?: u64, x_milli?: 0..10000, y_milli?: 0..10000, text?: str(1..1024), chord?: str(1..64)}` | Performs one user-approved GUI step while the user watches. Rejects `com.softmax.app` and secure password fields (`AXSecureTextField`). |
| `macos.interrupted` | `macos.step` | event | `{action_id, reason: "user_escape" \| "focus_lost" \| "tcc_revoked" \| "kill"}` | Emitted immediately when a supervised step is aborted by the user or OS. |
