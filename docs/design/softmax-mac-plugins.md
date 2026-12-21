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

Aliases: `minecraft` → `com.mojang.minecraftlauncher`.
**TODO(craftmax):** `craftmax` / `craft max` currently map to the placeholder
bundle id `com.softmax.craftmax`, which only matches if such a bundle is
installed. CraftMax may instead be a Minecraft launcher profile; confirm its
launch mechanism and replace the placeholder entry in
`AppNameResolver.defaultAliases` rather than guessing. Until then a bundle
named "CraftMax" still resolves through the exact-name rule.

Per-plugin user-editable aliases are a follow-up.

## Roadmap (follow-up cards)

1. ~~Voice command router~~ and 2. ~~App launcher~~ — shipped (above).
3. Screen sharing to remote Macs (`surface.screen-sharing`).
4. Display surfaces — media and web windows (`surface.display`).
5. Installing plugins from Settings (as signed external adapters).

The built-in descriptors for 2–4 are already registered as placeholders.

## Non-goals

- **No in-process third-party code loading.** Softmax never `dlopen`s or links
  third-party plugin code. Third-party plugins install as signed external
  adapters, run out of process, and are verified as described in
  [external-adapters.md](../external-adapters.md).
- No change to the frozen surface catalog (`apps/softmax-mac/Surface/catalog.v1.json`).
