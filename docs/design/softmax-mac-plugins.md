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
4. Display surfaces — media and web windows (`surface.display`).
5. Installing plugins from Settings (as signed external adapters).

The built-in descriptors for 2–4 are already registered as placeholders.

## Non-goals

- **No in-process third-party code loading.** Softmax never `dlopen`s or links
  third-party plugin code. Third-party plugins install as signed external
  adapters, run out of process, and are verified as described in
  [external-adapters.md](../external-adapters.md).
- No change to the frozen surface catalog (`apps/softmax-mac/Surface/catalog.v1.json`).
