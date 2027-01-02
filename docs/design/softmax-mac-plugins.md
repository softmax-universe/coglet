# Softmax.app plugins

Softmax.app capabilities (voice app launching, screen sharing to remote Macs,
media/web display surfaces, external adapters) are modelled as **plugins** that
are listed, enabled and disabled under Settings → Plugins. This document
describes the foundation slice (registry + Settings) and the roadmap. The slice
itself registers plugins but implements no plugin behavior.

## Plugin kinds

`PluginKind` (`Sources/SoftmaxCore/Plugins/PluginRegistry.swift`):

- **voiceCommand** — a local intent matched on the transcript *before* hub
  delivery. A matching command is handled on this Mac; non-matching transcripts
  continue to the hub unchanged.
- **surface** — a native window or runtime extension surface
  (`ExtensionSurfaceHandler`, installed through `RuntimeHost.install{Screen,Overlay,MacOS}Surface`).
- **adapter** — an existing signed external adapter process
  ([external-adapters.md](../external-adapters.md)).

A plugin may declare several kinds.

## Registry

`PluginRegistry` (`@MainActor`, `ObservableObject`, no AppKit) owns the list of
`PluginDescriptor`s (`id`, `name`, `summary`, `kinds`, `source`, `enabledByDefault`)
and a single `ShellModel.plugins` instance.

- **Built-in** plugins (`source: .builtIn`) are registered by the app at launch.
  Their enablement is stored in `UserDefaults` under `plugins.enabled.<id>`. An
  explicit user choice overrides `enabledByDefault` and survives relaunch.
- **External** plugins (`source: .external(adapterID:)`) mirror the verified
  adapters found by `AdapterHostSupervisor`. Their toggle delegates to
  `AdapterHostSupervisor.setEnabled`; the supervisor's
  `externalAdapter.enabled.<id>` key remains the only source of truth and the
  registry stores nothing for them.

### Enable / disable semantics

A built-in implementation conforms to `SoftmaxPlugin`
(`descriptor`, `activate()`, `deactivate()`). On registration the registry
activates it only if it is enabled, so a disabled plugin is never activated at
launch. Toggling calls `activate()`/`deactivate()` exactly once per transition.
`deactivateAll()` runs at termination. The registry publishes changes so later
slices can start and stop plugins reactively.

Plugin toggles in Settings are *local-only* controls
(`.localOnlySetting(id: "settings.plugins.<id>.enabled", ...)`): they are visible
in the catalog but cannot be invoked through the guest `ControlRegistry`.

## Settings

Settings → Plugins (`SettingsTab.plugins`, route `plugins`, symbol
`puzzlepiece.extension`) lists built-in plugins on one line each, in two groups.
**Accounts** have one button each (connecting also switches the plugin on).
**On this Mac** plugins and external adapters have a switch. Errors and setup steps
show in the row. Google's permission shows next to the button that can open its
sign-in page, and a connected account says beside **Disconnect** that it also
signs out your other Macs. The full descriptions, and the switches that stop using an account on
this Mac only, are under **Privacy and access**. The External Adapters block that previously lived under Connections &
Advanced moved here, including the refresh button.

## Voice commands and the App Launcher

`VoiceCommandRouter` (`SoftmaxCore/Plugins/VoiceCommand.swift`) holds the
`VoiceCommandPlugin`s in registration order and asks each *enabled* one to
`match` the transcript; the first match is `perform`ed. It is called from
`ShellModel.deliverConversation` before any hub delivery, so it covers voice
(`RealtimeVoice`) and typed input alike. A handled turn is shown in the
conversation as the user's words plus a short confirmation, plays the existing
sound cue, and is never sent to the hub. No match (or no enabled plugin) leaves
the turn byte-identical to before.

Matching is deterministic and conservative: at most 8 words, a leading verb
(`run`, `open`, `launch`, `start`, `switch to`; an optional leading "please"),
and trailing/leading filler (`please`, `the`, `app`) is ignored. Questions or
longer sentences ("how do I run Minecraft on Linux") fall through.

**App Launcher** (`voice.app-launcher`, enabled by default, toggle in Settings →
Plugins) resolves the spoken name against installed `.app` bundles only
(`AppNameResolver`): normalized exact display-name match, then the alias table,
then token/prefix fuzzy matching above a minimum score. Two equally good
candidates produce "I found X and Y — which one?" as a local message and launch
nothing. A running app is activated rather than relaunched; otherwise it opens
via `NSWorkspace.openApplication(at:configuration:)` with `activates = true`.
Speech never becomes a path: only bundles found by the scan are launched.

Aliases: `minecraft` → `com.mojang.minecraftlauncher`. CraftMax is a standalone app
(not a Minecraft launcher profile) with bundle id `com.softmax.craftmax`; `craftmax`,
`craft max` and the speech-to-text variants `craft macs` / `kraft max` map to it, and
Minecraft and CraftMax always resolve to different bundles.

Apps outside the scanned folders (`/Applications`, `/System/Applications`, CoreServices,
`~/Applications`), such as a CraftMax dev build, are found through LaunchServices: when an
alias names a bundle id the scan did not contain, the resolver asks
`NSWorkspace.urlForApplication(withBundleIdentifier:)` (behind the injectable
`AppLaunching.lookUpApp(bundleID:)` seam). The answer is accepted only if it is an `.app`
bundle whose own `Bundle(url:).bundleIdentifier` equals the alias id. This lookup applies
to alias ids only, never to exact-name or fuzzy matches, so speech still never becomes a
path.

Per-plugin user-editable aliases are a follow-up.

## Roadmap (follow-up cards)

1. ~~Voice command router~~ and 2. ~~App launcher~~ — shipped (above).
3. ~~Screen sharing to remote Macs~~ — shipped as the `voice.screen-sharing` plugin (below).
4. ~~Display surfaces — media and web windows~~ — native host landed as the
   `display-surfaces` plugin (below); voice and coglet entry points follow.
5. Installing plugins from Settings (as signed external adapters).

Installing plugins (5) is still unimplemented.

## Screen Sharing (`voice.screen-sharing`, kinds `voiceCommand` + `adapter`)

A built-in plugin, enabled by default and toggleable in Settings → Plugins. Say
"connect to Mac Mini One" (also "screen share …", "share screen with …", "open screen
sharing to …", "remote into …") and Softmax opens macOS's own Screen Sharing.app with
`NSWorkspace.shared.open(vnc://<host>)`. Screen Sharing handles authentication,
Keychain-stored credentials and High Performance mode: Softmax implements no VNC/RFB
client and stores no passwords. Disconnecting is left to the user.

- `RemoteComputer` (`SoftmaxCore/Plugins/RemoteComputers.swift`): `id`, `name`,
  `aliases`, `host`. The saved list lives in `UserDefaults` under
  `plugins.screen-sharing.computers`; only saved computers are voice-addressable.
- Default seed: the first time the list is loaded, and only while that defaults key has
  never been written, `RemoteComputerStore` saves `RemoteComputerStore.seed`: "Mac Mini One"
  (aliases `mac mini 1`, `mini one`, `daveey mini 1`) → Tailscale host `daveey-mini-1`, so
  a fresh install answers "connect to Mac Mini One" with exactly `vnc://daveey-mini-1`.
  Any save (even an empty list) writes the key, so a seed the user deleted stays deleted.
- `RemoteComputerHost.validated` (pure) accepts a Tailscale MagicDNS name, a `.local`
  Bonjour name, an IPv4 or an IPv6 address and nothing else: no scheme, credentials,
  port, path, query or whitespace; at most 253 bytes; hostname / IPv4 / IPv6 charset only.
  Hosts are re-validated on every load and again right before opening, and the URL is
  always exactly `vnc://<host>` (IPv6 bracketed). `perform` re-resolves the saved computer
  by id, so speech never becomes a host.
- `RemoteComputerMatcher` (pure): normalizes case and punctuation (hyphens separate words),
  maps spoken numbers (`one` → `1` … `twelve` → `12`) so "Mac Mini One" matches
  `mac-mini-1` and "Mac Mini 1", then exact name > alias > token/prefix fuzzy match above
  a minimum score. A digit in the request must appear in the name, so "mac mini three"
  never opens Mac Mini 1. Two equally good computers produce "I found X and Y — which
  one?" as a local message and open nothing; unknown names fall through to the hub.
- Discovery is best effort and suggestion-only. `RemoteComputerDiscoverer` browses
  Bonjour `_rfb._tcp` with `NWBrowser` only while the Screen Sharing settings are on
  screen. If the Tailscale CLI exists at a known path, "Import Tailscale peers" runs one
  `tailscale status --json` (5 s timeout, no polling, no Tailscale API) and parses peers
  with `RemoteComputerDiscovery.parseTailscaleStatus`. The user adds a suggestion to make
  it addressable.
- Settings → Plugins → Screen Sharing lists, adds, edits and removes computers and shows
  the Discovered section. Every control uses `.localOnlySetting`, so none can be invoked
  through the guest `ControlRegistry`.

### Local Network permission

Bonjour browsing triggers the macOS Local Network prompt and requires both
`NSLocalNetworkUsageDescription` and `NSBonjourServices` containing `_rfb._tcp` in
`apps/softmax-mac/Info.plist` (both are set). Without the `_rfb._tcp` entry the browse
fails silently. Opening a `vnc://` URL needs neither. If the user denies Local Network
access, discovery stays empty and saved computers keep working.

### Video and audio generation (`media-generation`, kind `adapter`)

Off until switched on in Settings, because it spends money on the person's Gemini key.

| Tool | Arguments | Model |
| --- | --- | --- |
| `media.generate_video` | `prompt` (<= 2000 B), `duration_seconds` 3-8 (default 5), `aspect_ratio` `16:9`\|`9:16`, `image_url` | `gemini-omni-1.2-flash` |
| `media.generate_audio` | `kind` `speech`\|`music`, `prompt` (speech <= 1500 B), `voice` (speech only) | `gemini-3.8-flash-tts`, `lyria-3-clip-preview` (30 s) |

Both answer `{url, kind, bytes}`; play a video with `display.show` kind `movie`,
and audio with `display.show_audio`.

- **Credential.** `token-broker exec --scope user/coglet-gemini-api-key` once for each request. The key stays
  in memory and goes only in a header to `generativelanguage.googleapis.com`; redirects are refused.
- **Privacy.** The prompt and reference picture go to Google (`store: false`). `image_url` must be a
  PNG or JPEG of at most 4 MB inside the surfaces folder. The planner refuses both tools once a turn
  has read a web page or private things.
- **Bounds.** 180 s for Gemini, 40 MB reply, 25 MB clip. The hub waits up to 200 s and starts no
  clip with less than 110 s of the turn left. One clip at a time; AVFoundation checks that the result
  can play and is at most 9 s for video, 31 s for music or 120 s for speech, otherwise it is discarded.
- **Files.** `surfaces/media/` (mode 0700), named by what the bytes are. Each save removes clips older
  than 7 days and keeps at most 20 files and 300 MB. Only the store's own `media-*` files are removed.

## Non-goals

No embedded remote-desktop view (a later "remote screen surface" plugin could use
ScreenCaptureKit/VNC), no password storage, no Tailscale API calls, no change to the
frozen surface catalog.

## Display surfaces (`display-surfaces`, kind `surface`)

A built-in plugin, enabled by default and toggleable in Settings → Plugins. It
owns native, regular resizable windows for images, movies and web pages. They
are ordinary `NSWindow`s with SwiftUI content registered with
`SoftmaxWindowExclusionRegistry` (so screen capture excludes them like other
Softmax windows). They are **not** in `SoftmaxApp.appWindows` and do not change
the frozen `apps/softmax-mac/Surface/catalog.v1.*`.

- `DisplaySurfaceManager` (`Sources/SoftmaxCore/Plugins/DisplaySurfaces/`,
  `@MainActor`): `open(_ content: DisplayContent, title:) -> SurfaceID`,
  `close(_:)`, `list()`. `DisplayContent` is `image(URL)`, `movie(URL)` or
  `web(URL)`, `text(String)` or `table(String)`. At most 8 surfaces are open; opening a ninth closes the oldest.
  Windows come from an injected `DisplaySurfaceHost`, so lifecycle is
  unit-tested without AppKit.
- Typed entry point for other plugins and voice commands:
  `shell.displaySurfaces.open(...)` (also `open(urlString:kind:title:)`).
  Disabling the plugin closes every surface and makes `open` throw
  `DisplaySurfaceError.pluginDisabled`.
- `DisplayURLPolicy` (pure): `https://` allowed; `http://` only for
  `localhost`/loopback; `file://` only under
  `~/Library/Application Support/Softmax/surfaces/` or a file the user picked in
  an open panel (symlinks and `..` resolved before comparing); URLs with
  credentials or over 8 KB are rejected, as are `javascript:`, `data:`, `blob:`
  and custom schemes.
- Views (`Sources/SoftmaxApp/Plugins/DisplaySurfaces/`): `ImageSurfaceView`
  (aspect-fit, zoom), `MovieSurfaceView` (`AVPlayerView` in an
  `NSViewRepresentable`; the player is stopped and released on close through
  `MoviePlayerHandle`), `WebSurfaceView`
  (`WKWebView`, non-persistent data store, every navigation re-checked against
  `DisplayURLPolicy`, popups load in the same surface or are refused, downloads
  and file pickers refused). The Console's own navigation policy is unchanged.
- A web surface has a slim native bar above the page: Back, the current host
  (the file name for a `file://` page) and, for `http(s)` pages only, Open in
  Browser, which hands the current URL to the default browser on a click. The
  bar follows Text size and Appearance; the page is not restyled. The buttons
  are not in the app control registry. Once a page is shown, the host changes
  only when another page commits or a load fails. Back is disabled when there
  is no history or the previous entry would be refused (a file behind a web
  page).
- Redirects and local access: image loads use a `URLSessionTaskDelegate` that
  cancels any redirect `DisplayURLPolicy` would not admit, cap the body at
  64 MB and read local files off the main actor. A web surface that is showing
  remote content cannot navigate to `file://` URLs. A `file://` page gets read
  access to itself only, except inside the Softmax surfaces folder where its own
  directory is granted so bundled assets work. **Residual risk:** movies use
  `AVPlayer`, which has no redirect hook, so only the initial movie URL is
  checked against the policy; redirects/HLS segments it follows are not
  re-validated.
- Manual exercise: Settings → Connections & Advanced → Advanced & Developer →
  “Open URL in Surface…” / “Open File in Surface…”.
- **Live verification:** signed `softmax-mac-v0.0.1-rc30` aborted on opening a
  movie surface (web and image surfaces worked): it used SwiftUI `VideoPlayer`
  and did not link `AVKit.framework`. `release.py` and the deep CI Release build
  now fail if AVKit is not linked.

  Re-checked 2026-12-23 on `daveey-mini-1` (macOS 27.2.1, 26B131) with the
  installed, notarized 0.0.1-rc32 (build 949), which links `AVKit.framework`:
  - **Pass:** an H.264 `file://` movie opened in a surface and played to the end
    of its 60 s timeline; same process before and after, no new crash report
    ([playing](../evidence/softmax-mac-rc32/movie-playing.png),
    [ended](../evidence/softmax-mac-rc32/movie-ended.png)).
  - **Pass:** Settings → Plugins lists the three built-ins and the Baby Bear Room
    adapter, and Connections & Advanced has no second External Adapters block
    ([built-ins](../evidence/softmax-mac-rc32/plugins-built-in.png),
    [adapters](../evidence/softmax-mac-rc32/plugins-adapters.png),
    [connections](../evidence/softmax-mac-rc32/connections-advanced.png)).
  - **Pass:** Screen Sharing shows the seeded "Mac Mini One" → `daveey-mini-1`
    ([computers](../evidence/softmax-mac-rc32/screen-sharing-computers.png)).
  - **Defect seen:** Baby Bear Room showed "Unable to start — retrying" while an
    orphaned copy of the adapter (parent PID 1) still held its lock file. That
    the lock causes the failure is inferred, not tested.

  The two checks rc32 left open were run later the same day on the same host,
  with the then-installed, notarized 0.0.1-rc33 (build 952), which also links
  `AVKit.framework`. They were observed through the Accessibility API and
  `UserDefaults`:
  - **Pass:** with an H.264 `file://` movie surface open and playing, turning
    Display Surfaces off closed its window. The app kept running (same process).
  - **Pass:** Voice app launching, turned off, was still off after quitting and
    relaunching `/Applications/Softmax.app` (new process), both in the stored
    setting and on the Settings switch.

  Both switches were turned back on afterwards and the app was left running.

Text and table content is rendered literally in native selectable views with a Copy button,
never HTML or a web view; links are not followed. Tables are TSV with a nonempty header
and at least one data row, at most 200 rows including the header and 20 columns; all
rows must have the same width. CRLF and a final newline are accepted, with no quoting
or escaping. Invalid content is refused before replacement or cap eviction. Inline
surfaces omit `url` from show/list results, and list does not echo their content.
No new plugin or permission is added; the existing Display surfaces switch owns them.

### Follow-ups

1. Voice commands “show <url>” / “play <movie>” through the voice command
   router, calling `shell.displaySurfaces.open`.
2. Expose surfaces to coglets with a runtime `ExtensionSurfaceHandler`
   (`display.open` / `display.close` / `display.list`), modelled on
   `ScreenSurfaceOwner` in `ExtensionSurfaceOwners.swift`. (The hub's Computer planner
   already has agent tools; see "Agent tools" below.)
3. Now Playing integration and richer document viewers (BabyBear
   `NativeMediaSession` / `PodLensDocumentViewer`).

### Workspace shelf and live cards

The same Display surfaces switch, eight-window cap, close/list ownership and
capture-exclusion registry also cover two compact floating workspace windows:

- `display.stage_files` takes `urls` (1–32 local file URLs). The existing
  `DisplayURLPolicy` admits only the surfaces folder or user-chosen paths, not
  arbitrary search results. The shelf offers QuickLook thumbnails, Finder reveal
  and native file-URL drag-out. It neither copies nor moves the source files.
  Reveal, drag and thumbnail requests recheck the file policy. Missing previews
  use a document placeholder; files remain subject to normal filesystem access.
- `display.pin_widget` takes a literal `title` (160 UTF-8 bytes), optional `detail`
  (2048 bytes), `progress` (0–1), `deadline` (Unix seconds), and `metrics` (up to
  eight `{key, value}` pairs, 80/160 bytes). It returns an `id`.
- `display.update_widget` takes that `id` and the same fields, replacing data
  in place without creating, focusing or moving a window. Omitted optional fields
  clear. Only agent-opened live cards can be updated. Timers count down locally;
  build/CI/Forge status and metrics are pushed by the caller, never polled by
  the view. There are no embedded scripts, links or automatic actions.

Both use Settings Text size and Appearance, wrap literal labels inside a
vertical scroll view, and initially align along the visible screen edge.
Screen changes and resizing reclamp them to the visible work area. Close via
its native window button or `display.close`; disabling the plugin closes all
windows and releases thumbnail tasks, live views and screen observers. These
are ephemeral windows, not persisted desktop widgets. No new permission or
entitlement is required.


## Agent tools (Computer planner)

Voice phrasings such as "run X" are handled locally by the voice-command router. Everything
else ("show me the Tahoe weather radar", "play the trailer for Dune", "close that window",
"connect me to Mac Mini One") goes through the hub's Computer planner, which can call these
tools. The hub's `coglet_llm::computer::CAPABILITIES` allows them (the bridge limit is
`CAPABILITIES.len()`), the Mac registers them over `domains.sock`, and the planner's system
prompt tells the model to use `display_show` for "see/watch/show" requests and
`apps_launch` / `screen_share_connect` for apps and remote computers.

| tool | arguments | result |
|---|---|---|
| `display.show` | `kind` (`image`\|`movie`\|`web`\|`text`\|`table`); old kinds require `url`, new kinds require `text` instead (<= 8192 UTF-8 B); optional `title` (<= 200 B), `replace_id` | `{id, kind, url}` (no `url` for text/table) |
| `display.close` | optional `id` (omit = close every agent-opened surface) | `{closed: n}` |
| `display.list` | none | `{surfaces: [{id, kind, title, url}]}` (agent-opened only; no `url` for text/table) |
| `display.show_map`, `display.update_map` | see the adapter's [README](../../apps/softmax-mac/Sources/SoftmaxApp/Plugins/DisplaySurfaces/README.md) | `{id, kind}` |
| `display.show_audio` | `url` (same policy as `display.show`), optional `title`, `transcript` (<= 150 ordered `{start, end, text}`, 8192 UTF-8 B of text; all arguments <= 16 KiB) | `{id, kind}`; opens paused |
| `display.seek_audio` | `id`, `seconds` (0-3600), optional `span` (transcript index) | `{id, seconds}`; only windows these tools opened |
| `display.show_code` | `text`, `language?`, `line?`, `title?` | `{id, kind}`; read-only, line numbers, jump-to-line |
| `display.show_diff` | `text` (unified diff), `layout?` (`unified`\|`side_by_side`), `review?`, `title?` | `{id, kind}`; no patch is applied |
| `display.append_log` | `text`, `id?`, `title?` (new window only) | `{id, kind}`; keeps the newest 64 KiB / 2000 lines |
| `display.diff_decisions` | `id` | `{id, decisions: [{hunk, approved}]}`; polled, agent-opened review diffs only |
| `apps.launch` | `name` (<= 200 B) | `{launched}`; ambiguous: `{error: "Ambiguous", candidates: [<= 5]}`; none: `{error: "Unknown"}` |
| `apps.quit` | `name` (<= 200 B) | `{quit}` after exit; `{error: "Ambiguous", candidates}`, `"NotRunning"`, `"Denied"`, `"Refused"` or `"StillRunning"` |
| `system.battery_disk` | none | `{battery_percent, charging, on_mains, minutes_left` or `minutes_to_full, disk_free_bytes, disk_total_bytes}`; no battery fields without a battery; `unreadable: [names]`; nothing readable: `{error: "Unavailable"}` |
| `screen_share.connect` | `computer` (<= 200 B) | `{connected_to}`; unknown: `{error: "Unknown", known: [names]}` |
| `music.now_playing` | optional `player` (`spotify`\|`music`) | `{player, state, volume, untrusted_title, untrusted_artist, untrusted_album}`, without fields that are empty |
| `music.control` | `action` (`play`\|`pause`\|`next`\|`previous`\|`set_volume`), `volume` (0-100, only with `set_volume`), optional `player` | the same, half a second after the action |
| `music.play` | `query` (<= 200 B), `kind` (`track`\|`album`\|`artist`\|`playlist`) | the same for Spotify, with `found: {kind, untrusted_name, untrusted_by}`; `{error: "NotOpen"}`, `"SignedOut"`, `"NotFound"`, `"NotStarted"` or `"Refused"` |
| `reminders.set` | `text` (<= 200 B), and one of `in_seconds` (1 second to 366 days) or `at` (local `YYYY-MM-DDTHH:MM:SS`) | `{id, text, due}`; `{error: "InThePast"}`, `"InvalidTime"` or `"TextTooLong"`; at 50 waiting: `{error: "TooMany"}` |
| `reminders.list` | none | `{now, reminders: [{id, text, due}]}` |
| `reminders.cancel` | `id` | `{cancelled}`; none: `{error: "Unknown"}` |
| `calendar.events` | optional `from` and `to` (local `YYYY-MM-DDTHH:MM:SS`, at most 31 days, default the next 7 days) | `{now, from, to, events: [{untrusted_title, start, end}]}`, an all-day event with `all_day`, `first_day` and `last_day` instead; past 25 events, `left_out`; `{error: "NotAllowedYet"}`, `"NotAllowed"`, `"InvalidTime"` or `"InvalidRange"` |
| `slack.search` | `query` (<= 500 characters), optional `hours` (1-8760, newest first) | `{messages: [{untrusted_from, untrusted_channel, untrusted_text, at}], more}`, at most 20 |
| `github.notifications` | none | `{unread: [{untrusted_title, repository, about, why, at_utc}], maybe_more}`, at most 20 |
| `gmail.search` | `query` (<= 500 characters, Gmail's search syntax) | `{mails: [{untrusted_from, untrusted_subject, untrusted_text, at, unread}], more, failed}`, at most 10, and `failed` counts the ones on the list that could not be read |
| `googlecalendar.events` | optional `query`, `days` (1-31, default 7) | `{events: [{untrusted_title, untrusted_place, start, end}], more}` |
| `googledrive.search` | `query` | `{files: [{untrusted_name, kind, modified_utc}], more}` |
| `googledocs.read`, `googlesheets.read`, `googleslides.read` | `query` (part of a name) | `{found, untrusted_name, untrusted_text, cut, untrusted_other_names}` |
| `googlecontacts.search` | `query` | `{contacts: [{untrusted_names, untrusted_mails, untrusted_phones}]}` |
| `googletasks.list` | none | `{tasks: [{untrusted_title, untrusted_notes, due}], more}` |
| `clipboard.write` | `text` (<= 8192 UTF-8 B, not only spaces) | `{copied: true}`; `{error: "Denied" \| "Unavailable"}`. The text is never in the answer |
| `screen.capture` | `scope` (`active_display`, `active_window`, `cursor_display`, `window`), `window_id` (with `window` only), `max_edge_px` (512 to 2560) | `{data, width, height, display_id, app, window_title}`; `{error}`. Only while the Computer Use screen switch is on |
| `files.find` | `query` (<= 200 UTF-8 B, not only spaces) | `{files: [{untrusted_name, untrusted_folder, modified}], more}`, at most 20, newest first, with `not_searched: [folders]` when macOS keeps some closed; `{error: "NotAllowed" \| "TimedOut" \| "Unavailable"}` |
| `window.arrange` | `placement` (`left`\|`right`\|`top`\|`bottom`\|`fill`\|`centre`) | `{arranged, app}`; `{error: "NoAccessibility" \| "NoWindow" \| "NoAnswer" \| "Denied" \| "FullScreen" \| "NotMovable" \| "NotResizable" \| "NotMoved" \| "NotExact" \| "Unavailable"}` |

Errors are data: `{"error": "Denied" \| "Unsupported" \| "Unavailable" \| ...}`.

- **Plugins own their tools.** Each plugin declares a `PluginToolSet` (`SoftmaxCore/Plugins/PluginTool.swift`):
  its plugin id and, for each `PluginTool`, the name, description, closed argument schema and `perform`.
  The declaration sits with the plugin: `display.*` in `DisplayTools`, the others as `toolSet` on
  `AppLauncherCore`, `ScreenSharingCore`, `MusicControlCore`, `RemindersCore`, `CalendarCore`,
  `ClipboardCore`, `FileFindCore` and `AccountService`. Nothing in it knows the hub bridge, so a runtime handler can use it later.
- **Routing and gating.** `AgentToolDispatcher` only routes. `catalog()` offers a tool only while its plugin is
  enabled, and a call reaches only an enabled owner; otherwise it returns `Unavailable`. A tool name has one
  owner: `register` rejects a set with a taken name. Switching a plugin off
  (`PluginRegistry.onSwitchOff`) cancels its running calls, which answer `Unavailable`. Cancellation is
  cooperative: an effect that has already happened, such as an opened app, stays.
- **Registration.** The bridge re-reads the catalog at every registration, and
  `ShellModel.observeAgentToolPlugins` reconnects the bridge (`ComputerDomainBridge.refreshCatalog`)
  when a toggle changes the offered set.
- **A new tool** is added to its plugin's set and names (`AgentToolName.all` is the bridge's allowlist),
  and the hub must allow it too.
- **Policy reuse.** `display.show` goes through `DisplaySurfaceManager`, so `DisplayURLPolicy`
  applies unchanged (https; http loopback only; `file://` only inside allowed folders; no
  credentials, `javascript:`, `data:`). Agents cannot open arbitrary local paths. The policy
  is checked *before* `replace_id` closes anything. `apps.launch` resolves through
  `AppNameResolver` against installed `.app` bundles only; `screen_share.connect` resolves
  through `RemoteComputerMatcher` against saved computers only and always opens
  `vnc://<saved host>`.
- **Visibly agent-driven.** Agent-opened windows are titled "Shown by Babybear — <title>" and
  count toward the 8-surface cap (the oldest surface is evicted first, whoever opened it).
  `display.close` and `display.list` only touch agent-opened surfaces.
- **Why not in the frozen catalog.** The original five tools are validated against CBOR rules
  from the frozen surface contract (`apps/softmax-mac/Surface/catalog.v1.*`, `spec/`), which
  this change does not edit. The plugin tools are Mac-local plugin entry points, so
  `AgentToolArguments` (`SoftmaxCore/Plugins/PluginToolSupport.swift`) validates them with a strict
  local JSON check (closed objects, string types, byte limits) before any native effect, and
  `performComputerCall` dispatches them ahead of the CBOR path, which is unchanged. If they
  later move into the surface contract that needs an ADR (`docs/adr/`).

## System (`system`, kind `adapter`)

Off by default. The switch offers volume control and normal app quitting. `apps.quit`
uses `AppNameResolver` against running regular apps only, without installed-app or
LaunchServices lookup. It refuses Softmax and Finder, excludes non-regular system
processes, and reports ambiguity rather than choosing between processes. The native
controller rechecks the PID, bundle identity, path and exclusions before calling
`NSRunningApplication.terminate()`. It never forces termination. After a bounded
one-second wait, an app that remains open returns `StillRunning`, since a save
question or the app's refusal can keep it open. Disabling System removes both tools.
No new entitlement is requested.

## Music (`music-control`, kind `adapter`)

A built-in plugin, enabled by default. It lets the Computer planner see and control what
Spotify or Apple Music is playing. Sound in a Chrome tab stays with `browser.media`.

- **One fixed script.** `MusicScript` (`SoftmaxCore/Plugins/MusicControl.swift`) runs through
  `osascript` in the bounded process that `macos.script` uses. The model picks an action and a
  player from closed lists. Bundle IDs and the script are constants, and argv holds only a fixed
  word, a checked number and a checked Spotify address.
- **Consent is macOS's.** The first call to a player shows the system's Automation prompt for
  Softmax. A No comes back as `NotAllowed` and an unanswered prompt as `NoAnswer`.
  After a No, macOS does not ask again, so the Plugins page names the refused player and opens the
  Automation pane. The row goes away once that player answers, or when Softmax quits.
- **Nothing is started.** A closed player gives `NotOpen`, and the script checks again before it
  talks to one. With both open, the one that is playing is used, then a paused one, then any that
  answers. A tie goes to Spotify. If the other one could not be reached and nothing is known to be
  playing, the result carries a `note` that it may be the one playing.
- Track names come from whoever published them, so their keys start with `untrusted_`. They are cut
  to 200 characters on one line. After a web page has been read in a turn, these tools are refused,
  like the other Mac tools.
- **Playing by name is Spotify only.** `music.play` asks Spotify's Web API for the best match and hands
  its address to the script, so the sound comes from the Spotify app. For a playlist, the person's own
  come first (up to 200). Lookup and playing share 12 seconds.
- **Signing in.** On the Plugins page, the person gives the client ID of their own app at
  developer.spotify.com and signs in on Spotify's page in the browser (Authorization Code with PKCE, so
  there is no secret). The browser returns to a random port on 127.0.0.1. Spotify accepts any port
  there when the path matches a registered one, `/spotify/callback`. Softmax asks only to read the
  person's playlists. The ID is asked for once; after that the row has a "Connect Spotify" button. A Mac
  without one first asks the hub, which reads `user/spotify-client-id` (`SPOTIFY_CLIENT_ID`) from the
  person's token broker. The refresh token stays in this Mac's Keychain, and signing out deletes it.
  Spotify ends a sign-in after 180 days.
- **Spotify's rules.** Spotify's Developer Policy does not allow AI assistants or voice control, so it
  could cut this access off. That risk was accepted on 2026-12-23. Each person uses their
  own client ID; do not ship a shared one.
- Not yet: Liked Songs, queueing, and playing on another device.

## Reminders (`reminders`, kind `adapter`)

A built-in plugin, enabled by default, for timers and one-time reminders. It needs no macOS permission.

- **Saved first.** `RemindersCore` writes the list to this app's defaults before the tool answers. A
  reminder is removed only when the person closes it or cancels it, so it survives a restart.
- **Shown by Babybear.** A due reminder appears in the reply bubble with one sound, whatever the
  voice and text choices are, and stays until its close button is clicked. It waits while the person
  is talking, or a reply is arriving or on screen. If a reply or a failure message takes its place, it
  comes back afterwards. All that are due share the bubble, and closing it closes them all. A turn
  that works in Chrome can hold a reminder back for up to 5 minutes.
- **Hiding Babybear hides it.** A reminder that comes due brings Babybear up once. If the person hides
  Babybear, it stays hidden until Babybear is shown again or another reminder comes due.
- **Times.** `at` is this Mac's local time when the reminder is set, and is kept as one moment: after
  travel it still comes due at that moment. Changing the Mac's clock moves timers with it.
- **Only while Softmax runs.** One that comes due while the Mac sleeps or Softmax is closed appears
  within 30 seconds of waking, or at the next launch.
- Switching the plugin off keeps what is waiting and shows nothing until it is on again.
- Not yet: repeating reminders, snooze, and speaking the reminder aloud.

## Calendar (`calendar`, kind `adapter`)

A built-in plugin, **off by default**, that answers questions about the calendars in this Mac's
Calendar app. It only reads.

- **What leaves the Mac.** Titles and times of the events in the range go to the model that answers.
  Places, notes, guests and calendar names do not. Events that were cancelled or that the person
  declined are left out.
- **Consent.** Switching the plugin on shows macOS's own question. After a No, the tool returns
  `NotAllowed` and macOS is not asked again. The app needs
  `com.apple.security.personal-information.calendars` in its signature, because it uses the hardened runtime.
- **Strangers can write a title** by sending an invitation. The key starts with `untrusted_`, the text is
  cut to 200 characters on one line, and once a turn has read events the hub refuses everything except
  the calendar, connected accounts, and setting and listing reminders (`private::allowed_after`). So a title cannot make that
  turn open or show an address that carries other titles. Later turns are not covered: the answer stays in the
  short conversation history, and a title saved as a reminder comes back when reminders are listed.
- **The conversation log** keeps only the size of the events and of what follows from them, like visited pages.
- **Shared conversations.** If the person shares conversations with their cogent, an answer about the
  calendar is shared like any other.
- Not yet: adding events, places and guests, and a warning before a meeting starts.

## Connected accounts (`slack`, `github` and `gmail`, kind `adapter`)

Built-in plugins, **off by default**, that answer questions from the person's own accounts. They only read.

- **Two conditions.** The switch offers its tool, and it reads nothing until the person has also signed in, in
  their browser. Connect in Settings does both: it switches the plugin on and starts the sign-in. The app opens only `https://connect.composio.dev/` pages, and only
  after that press.
- **The hub does the reading** (`app_presence/accounts.rs`). The Mac registers the tool so that the switch decides,
  but the hub never passes the call on. It checks the switch again before each read.
- **Several Gmail accounts.** **Add** asks Composio for another sign-in under the same setting and permission, through
  the same link request (Composio's SDKs only guard a second one on their own side). Each account has its own
  **Make default**, **Disconnect** and, once its sign-in ends, **Sign in again**; the hub accepts only an account ID that
  Composio lists for this login name and setting. Searches read the default account, never one the model picks, and
  never another mailbox in place of an expired default. The hub asks Gmail for each account's address to label it, and
  keeps the addresses and the choice on this Mac only (`gmail-accounts.json`, mode 0600), so another Mac has its own
  default and doesn't list a sign-in that expired before it saw it. Disconnect only forgets a sign-in, without revoking
  it at Google, when another one may be for the same mailbox. That a second live sign-in leaves the first working is
  not yet verified.
- **Composio** keeps the sign-ins, and what is read passes through it. The hub takes the key of the person's own
  Composio project from `token-broker` (`user/composio-softmax-acceptance`). The sign-ins
  belong to the login name on the Mac (`softmax-<name>`), so a person's Macs with one login name share them, and
  Disconnect ends one for all of them. That separates people only by name: whoever has the key can reach every sign-in
  in the project, so each person needs a project and key of their own.
- **Disconnect** asks the service to end the sign-in. If that fails, Composio still forgets it, and the grant may stay
  listed at the service until the person removes it there. Settings then says so.
- **The key on the Mac.** This is separate from the `mcp` adapter of ADR-0049, which leases a session from the vault:
  here the hub on the Mac keeps the project key in memory, and asks the broker again when it is over 15 minutes old.
- **Why it cannot write.** Each tool makes only fixed requests that are in the code. The model gives only the search
  words and hours. The sign-in asks Slack only for `search:read.public`, `.private`, `.im` and `.mpim`, and GitHub only for
  `notifications`. GitHub's `notifications` also allows some small changes, such as marking them read, which
  nothing here does. Composio keeps each set of permissions under a versioned name (`config` in the code). Only a
  sign-in under that name and for this login name is used, so nobody should edit those sets at Composio.
- **Strangers can write a message or a title.** The same rules as for the calendar apply: `untrusted_` keys, short
  single lines, and no web, cards or other tools for the rest of a turn that has read any. The conversation log keeps
  only sizes. Answers stay in the short conversation history, and are shared if the person shares conversations.
- Slack's search cannot tell which messages are unread, and some workspaces do not allow it.
- **Gmail's sign-in allows more than reading.** Composio's own Google app offers only full mailbox access
  (`https://mail.google.com/`). The owner chose it over a Google app of their own that can only read. So for Gmail,
  only the hub's code keeps it to reading: it sends nothing but `GET` for a search and for the sender, subject and
  first words of at most 10 mails. The project key at Composio is not limited in that way: whoever has it can also
  send and delete mail while the person is signed in.

### Google products beside Gmail

Calendar, Drive, Docs, Sheets, Slides, Contacts and Tasks (`googlecalendar` to `googletasks`) are each a plugin of
their own, **off by default**, on the Google page of Settings.

- **One switch, one sign-in.** Each product asks Composio for its own permissions, which only read (Drive: names and
  details only), plus the account's address. It has its own accounts and default, as Gmail does.
- **Two switches that agree.** The app's offers the tool. The hub keeps its own in `<product>-accounts.json` (mode
  0600) and reads nothing while it is off or the file can't be read. Choosing a default account again repairs it.
- **Fixed requests.** Only `GET`. The model gives search words, and for Calendar a number of days. Calendar reads the
  main calendar, Tasks the default list, and Docs, Sheets and Slides the file changed last whose name fits (Sheets:
  `A1:Z200` of the first sheet, each filled cell behind its address). What is read counts as strangers' words, as above.
- **Not verified against Google:** that Composio's managed Google apps are approved for these permissions, and whether
  Disconnect for one product also ends another product's sign-in of the same account. Then that one says so and asks
  to sign in again.

## Clipboard (`clipboard`, kind `adapter`)

A built-in plugin, **off by default**, so that "copy that" works. It needs no macOS permission or entitlement.

- **Write only.** `clipboard.write` replaces what is on the clipboard with plain text. Nothing reads the
  clipboard: the app's seam (`ClipboardWriting`) has no way to.
- **After strangers' words.** Once a turn has read a web page, private app data, the calendar or an
  account, the hub refuses the call, so none of those can choose what the person pastes. Later turns are
  not covered: words that stayed in the short conversation history can be copied when the person asks.
- **Not repeated.** The result never holds the text, and the call's step in the conversation log keeps only
  the size of its arguments. The model is told not to repeat the text in its reply. The log still has
  what the person said and what was answered, as for any turn.
- The clipboard is the usual one, so Universal Clipboard and clipboard history apps see the text.

## Find files (`files`, kind `adapter`)

A built-in plugin, **off by default**, that answers "where is the invoice I downloaded". It only reads names and dates.

- **Names only.** `files.find` asks Spotlight (`NSMetadataQuery`) for file names that contain the query, ignoring case
  and accents, in Desktop, Documents, Downloads and Pictures, the folders `macos.open_file` allows. No file is opened
  and no contents are searched or read. A Mac or folder that Spotlight does not index gives no results.
- **What leaves the Mac.** The names of the files, their folders (relative to home) and their modification times go to
  the model that answers, at most 20 of them.
- **Left out.** Hidden items, the insides of packages, folders, links that lead outside the four folders, and paths with
  control characters or over 512 bytes. A link that stays inside counts as the file it leads to.
- **Bounded.** The answer comes within 5 seconds, else `TimedOut`. At most 1,000 matches are looked at, and `more`
  says that there are others.
- **Folder access.** Before a search the app opens each of the four folders (it lists nothing), so that macOS asks for
  access to Desktop, Documents and Downloads where it has not yet. A refused folder is named in `not_searched`, and
  with all four closed the answer is `NotAllowed`. No new entitlement is requested.
- **Strangers can write a name**, by sending or publishing a file. The keys start with `untrusted_`, and once a turn
  has found files the hub refuses the web, cards, apps and opening files (`private::allowed_after`). The person asks to
  open a result in the next turn. That turn knows the name from the short conversation history, so, as for the
  calendar, later turns are not covered. `macos.open_file` still refuses some of what can be found, such as archives,
  installers, scripts and web pages.
- **The conversation log** keeps only the size of the query, the results and what follows from them.
- **Shared conversations.** If the person shares conversations with their cogent, an answer after a search is not sent
  there.

## Windows (`window-arrange`, kind `adapter`)

A built-in plugin, **off by default**, for "put this on the left". It gives the existing Accessibility
permission a new use: moving and resizing another app's window. No new entitlement or permission is asked.

- **One window, found by the Mac.** The focused window of the frontmost app, or of the app just behind
  Softmax when Softmax is in front. The model gives only one of six placements: no coordinates, app
  or window names, scripts or keystrokes.
- **Its own screen.** The frame comes from the visible area (without menu bar and Dock) of the screen that
  shows most of the window. `centre` keeps the size, shrinking a resizable window that is too large.
- **Refused.** Softmax's own windows, full-screen windows, windows that cannot be moved and, for all but
  `centre`, windows that cannot be resized. Without the Accessibility grant the answer says so, and the
  tool never prompts for it.
- **After strangers' words.** Once a turn has read a web page, private app data, the calendar or an
  account, the hub refuses the call, as it does for every tool that changes the Mac.

## Non-goals

- **No in-process third-party code loading.** Softmax never `dlopen`s or links
  third-party plugin code. Third-party plugins install as signed external
  adapters, run out of process, and are verified as described in
  [external-adapters.md](../external-adapters.md).
- No new operations in the frozen surface catalog (`apps/softmax-mac/Surface/catalog.v1.json`).
  It only knows the route of the Plugins page, so that the page's controls can register.
