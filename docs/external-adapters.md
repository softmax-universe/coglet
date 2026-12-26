# External adapters on macOS

Softmax can host separately installed Developer ID adapters without embedding their
product-specific code. This is a local-only administrator feature, not a guest
installation API. Settings → Plugins lists external adapters next to built-in
plugins; its actions cannot be invoked through the guest ControlRegistry. The
Console shows each loaded adapter under Surfaces as running, failed or switched
off, and says there when an installation could not be loaded. See
[Softmax.app plugins](design/softmax-mac-plugins.md) for the plugin model.

## Installation contract

Install each adapter under
`~/Library/Application Support/Softmax/adapters/<id>/manifest.json`:

```json
{
  "id": "example-room",
  "name": "Example Room",
  "executable": "current/ExampleAdapter.app/Contents/MacOS/example-adapter",
  "signing_identifier": "com.example.adapter",
  "enabled_by_default": false,
  "arguments": [],
  "environment": {}
}
```

Required invariant: the adapters root, adapter directory, manifest, executable,
and every intermediate component below the root must be owned by the current
user, private (`mode & 0077 == 0`), and non-symlinked. Directories must be real
directories and files regular files. The executable must have execute permission.
Suggested mechanism: installer-created directories mode 0700, manifest mode 0600,
and executable mode 0700. `current` must be a real directory, not a symlink. Do not
chmod a signed bundle after installation without checking its signature again.
The installer must preserve valid bundle resources and sealed code.

The code must pass Apple's all-architectures static-code validation for a
Developer ID Application certificate from team `Z7589R323Y`, the exact manifest
signing identifier, and hardened runtime. Unsigned local scripts cannot run in
production. The manifest is not a source of digest pins or signing authority.
Every launch, restart, and refresh revalidates the installation; a changed signing
identifier requires a fresh catalog refresh.

The user's explicit enable/disable preference overrides `enabled_by_default` and
survives refreshes. Invalid installations fail closed and are not launchable.
The installer owns installation and staged updates; Softmax does not download,
chmod, repair, or mutate adapter bundles.

## Child lifecycle and consent

Required invariant: an adapter must monitor its inherited stdin for EOF and exit
promptly on EOF, including while it is otherwise idle. It must not detach from
Softmax, inherit the pipe into long-lived descendants, or launch itself through
LaunchServices. Suggested mechanism: a dedicated stdin-reader task that shuts
down the adapter when it reads zero bytes. Softmax launches the executable
directly, retains only the pipe's write end, and closes it when stopping. The OS
closes that end after a parent crash or SIGKILL. This is a cooperative protocol;
Softmax cannot make arbitrary third-party code obey it.

As a backstop, before launching an adapter (and on refresh for a disabled one)
Softmax terminates stale copies left by a dead host, so they cannot keep its
single-instance lock. A process is stale only if it belongs to the current user,
has been adopted by launchd (parent PID 1), and runs the manifest executable's
file name from inside that adapter's directory. Its descendants are terminated
with it. Do not run an adapter executable independently from that directory, for
example as a LaunchAgent: it matches this definition.

Softmax sends SIGTERM, waits a bounded interval, then uses SIGKILL for a child
that remains running. Unexpected exits back off from one to thirty seconds.
Exit 75 requests an immediate restart after a staged update; the new executable
is still reverified. Standard output and error are discarded rather than logging
adapter secrets. Inherited and manifest environments are merged, then all
`DYLD_*` and `PYTHON*` keys are removed.

Direct spawning preserves the responsible-process chain used by macOS consent
attribution. Usage strings and hardened-runtime entitlements are declarations,
not permission grants: verify actual microphone, camera, local network,
Bluetooth, and AppleEvents attribution on the target signed release and OS.
No adapter may bypass macOS consent or claim that enabling it grants consent.

## Headless host

Set `defaults write com.softmax.app headlessRoomHost -bool YES`, or launch the
app with `--headless`. Headless mode hosts enabled adapters without onboarding,
permission recovery, voice hotkeys, hub, browser bridge, orb, or Face prewarming.
Reopening the app does not summon the Face panel. The status menu and Settings
remain available for local administration. Remove the default (or set it to NO)
and launch without the argument to restore normal operation.

`--ui-testing` always disables headless mode and adapter discovery, even when the
host's real preferences or adapter directory are populated. UI and design
snapshot fixtures must not enumerate real adapter installations.
