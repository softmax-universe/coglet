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
`puzzlepiece.extension`) lists built-in plugins and external adapters, each with
a switch. The External Adapters block that previously lived under Connections &
Advanced moved here, including the refresh button.

## Roadmap (follow-up cards)

1. Voice command router — match transcripts locally before hub delivery.
2. App launcher — voice-driven app launching (`voice.app-launcher`).
3. Screen sharing to remote Macs (`surface.screen-sharing`).
4. ~~Display surfaces — media and web windows~~ — native host landed as the
   `display-surfaces` plugin (below); voice and coglet entry points follow.
5. Installing plugins from Settings (as signed external adapters).

The built-in descriptors for 2–3 are still registered as placeholders.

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
  `web(URL)`. At most 8 surfaces are open; opening a ninth closes the oldest.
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
  (aspect-fit, zoom), `MovieSurfaceView` (`AVKit.VideoPlayer`; the player is
  stopped and released on close through `MoviePlayerHandle`), `WebSurfaceView`
  (`WKWebView`, non-persistent data store, every navigation re-checked against
  `DisplayURLPolicy`, popups load in the same surface or are refused, downloads
  and file pickers refused). The Console's own navigation policy is unchanged.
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

### Follow-ups

1. Voice commands “show <url>” / “play <movie>” through the voice command
   router, calling `shell.displaySurfaces.open`.
2. Expose surfaces to coglets with a runtime `ExtensionSurfaceHandler`
   (`display.open` / `display.close` / `display.list`), modelled on
   `ScreenSurfaceOwner` in `ExtensionSurfaceOwners.swift`.
3. Now Playing integration and richer document viewers (BabyBear
   `NativeMediaSession` / `PodLensDocumentViewer`).

## Non-goals

- **No in-process third-party code loading.** Softmax never `dlopen`s or links
  third-party plugin code. Third-party plugins install as signed external
  adapters, run out of process, and are verified as described in
  [external-adapters.md](../external-adapters.md).
- No change to the frozen surface catalog (`apps/softmax-mac/Surface/catalog.v1.json`).
