# Contributed display presentations

`DisplayContent` retains the typed built-in payloads, and adds the open-ended
`presentation(DisplayPresentation)` envelope. Existing display tools and all
existing built-in kinds retain their admission checks and window lifecycle.

A trusted in-process plugin implements `DisplaySurfacePlugin.surfaceKinds` and
is installed with `PluginRegistry.registerSurfacePlugin`. The app attaches its
manager using `attachDisplaySurfaces` before installing contributions. Registration
is atomic and rejects collisions, including built-in names. Kind names are bounded
lowercase ASCII identifiers. Disabling the owner closes its presentations;
re-enabling restores admission. Master display disable and the eight-window cap
apply to contributed and built-in presentations together.

Each `DisplaySurfaceKind` supplies a description, a closed tool payload schema,
a validator, and a session factory. The session supplies a SwiftUI `AnyView`
(an `NSViewRepresentable` can wrap AppKit), an update operation and an idempotent
close operation. Validation must be synchronous and free of effects. Updates
must leave the view unchanged when returning false. Sessions release any native
resources on close. The host refreshes the session's view after accepted updates
and wraps it in `SoftmaxWindowRoot` for the app's Text size and Appearance settings.
It uses the same cascading, resizable, capture-excluded window as built-ins.

The manager validates the envelope URL with `DisplayURLPolicy` and bounds text
before invoking the provider validator. Providers must not interpret opaque text
as executable code or treat it as permission to load unchecked file/network URLs.
Any additional URLs in a provider's own data must be checked against the same
policy; provider-specific validation can impose stricter limits.

## Companion app hook

The existing Computer tool catalog/dispatcher over authenticated `domains.sock`
now exposes `display.kinds`, `display.present`, and `display.update_presentation`.
The existing bridge authentication, ownership checks and plugin gates are unchanged.
`display.present` takes `kind`, optional `text`, `url`, and `title`; updates also
require the returned `id`. Updates and `display.close` can affect only windows
opened by that dispatcher, not arbitrary app windows. `display.kinds` advertises
provider descriptions and their bounded, closed payload schemas. Unknown and
disabled kinds are refused without opening a window.

A companion can pass a stream URL or a bounded opaque handle in text to a locally
installed provider. Registration of native factories remains in-process: socket
messages cannot install native code, load arbitrary Live UI bundles, or grant file
access. A companion needing a new renderer first needs a trusted local plugin;
this hook deliberately does not add a remote code-loading mechanism or new ingress.
