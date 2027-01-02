# Softmax for Mac

Menu-bar-first walking skeleton, macOS 14+, Swift 6 strict concurrency.
Bundle ID: `com.softmax.app`; display name: **Softmax**. The app is an
`LSUIElement` agent (no Dock icon). Face uses the Companion vectors in `Design/Face`;
some other shell surfaces remain placeholders pending design/polish integration.

## Next permitted release

- Press and release **⌘⌥** (either side, either order) from any app to open and
  focus the Babybear typing composer, including when Babybear is hidden. Use a
  bare chord: another key, click, Shift, Control, Fn or Caps Lock cancels it.
  Existing Command–Option shortcuts pass through unchanged. This uses the existing
  Input Monitoring grant and is ignored while recording a shortcut in Settings.
  If Option goes down first, its provisional voice capture is cancelled when
  Command joins; no speech is sent and the chord never hides Babybear.

- Double-tap either Option key to hide Babybear (not a show toggle). Use two clean
  taps of the same key, each under 250 ms, with at most 350 ms between taps.
  Typing, clicking, other modifiers and long holds cancel the gesture. It uses
  the existing Input Monitoring grant; without it, menu **Hide Babybear** still works.
  Shortcut recording ignores the gesture. Show Babybear and normal summon paths
  bring him back. With the floating orb enabled, the conversation closes and the
  orb remains a summon control; the saved orb setting is unchanged.
- Escape closes the bubble or stops the current turn; it never hides Babybear.
  Closing the bubble does not also stop the turn.
- For the next permitted app release: Option double-tap replaces Escape-to-hide.
  Normal talk-key capture still starts immediately, so the first tap can stop
  playback and play one start sound. The recognised second tap starts no capture,
  plays no second sound and sends no speech (hold or toggle mode).
  No keyboard permission or launch behaviour changes are needed.

## Build and run

On a Mac, install Xcode with a Swift 6 toolchain, select it with `xcode-select`,
and install [XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`).
From this directory:

```sh
cargo install cbindgen --version 0.29.2 --locked
bash ../../scripts/build-runtime-xcframework.sh
xcodegen generate
xcodebuild -project Softmax.xcodeproj -scheme Softmax \
  -destination 'platform=macOS' -derivedDataPath build build
open build/Build/Products/Debug/Softmax.app
```

Or open the generated project in Xcode, select the **Softmax** scheme and Run.
Do not commit the generated `.xcodeproj`. Local FaceMac resolves from
`../../surfaces/face-mac`; no network package dependency is needed.

The raw Xcode build is unsigned. For normal development use **`bash scripts/build-dev.sh`**
instead: build, sign embedded frameworks, sign the app, then verify its signature.
Stable permission grants and launch-at-login behavior require a consistently signed app.
To replace `/Applications/Softmax.app`, opt in with `bash scripts/build-dev.sh --install`.
This requires XcodeGen 2.44.1+ and a stable development signing identity (no ad-hoc
fallback). Set `SOFTMAX_DEV_SIGNING_IDENTITY` to an available certificate's SHA-1
fingerprint when automatic selection is ambiguous. The installer refuses a bundle whose
helpers or nested code lack their pinned signing identifiers (for example
`SoftmaxBrowserHost` must be `com.softmax.browser-host`). It verifies a `ditto`
staged `.next` bundle, gracefully stops only executables inside the installed app
(including bundled helpers), and swaps via `.prev` with rollback on rename or
post-install verification failure. It never merges app directories or force-kills
processes. Stale `.next`/`.prev` directories are preserved for inspection/recovery;
resolve them before retrying. No installation or process termination happens without
`--install`. Headless regressions: `python3 -m unittest discover -s scripts/tests -p test_dev_install.py -v`.
CI deliberately builds unsigned: its ZIP is not a distributable release.
Developer ID signing, notarization, DMG and Sparkle remain release work. Local
audio capture and global push-to-talk are implemented here. Local runtime hosting
is described below; hub enrollment and speech-provider delivery remain separate work.

## Embedded runtime

`RuntimeHost` runs the real WAMR runtime through the Swift surface SDK's C ABI
transport on a background actor. UI updates stay on MainActor. State, pinned
configuration, surface ledger, WAL and diagnostics are under
`~/Library/Application Support/Softmax/runtime/`. Settings › Connections & Advanced › Runtime & logs lists the
loaded ID, manifest version and state, and provides Restart runtime and Open logs.
The current runtime coordinator supports **one pinned coglet**, not a multi-coglet
registry; startup rejects unsupported operations rather than reporting them loaded.

To explicitly install the model-free speech fixture from the repository root:

```sh
rustup target add wasm32-wasip1
ROOT="$HOME/Library/Application Support/Softmax/runtime"
python3 apps/softmax-mac/tools/install_speech_echo.py --output-dir "$ROOT" --wal "$ROOT/state.wal"
```

The installer refuses replacement of an existing config/WAL. It is a development
fixture with real Wasm compilation/provenance, not signed hub publication. No demo
coglet or arbitrary code is silently installed by app launch. The product reads
trusted operator-owned `binding.json` and `runtime.json`; see `tools/README.md` and
the config schema. Each start opens the existing WAL and never replays failed work.
The first start after a reboot expires every unfinished action, fires timers due
within the clock jump, keeps all history and continues
([ADR-0070](../../docs/adr/0070-mac-runtime-reboot-recovery.md)).
A new surface ledger is provisioned only by the explicit installer; app startup
never creates one from missing history. Ledger loss or
unclean recovery fails closed. **Restart runtime** is the explicit local operator
reconciliation/reset, then new negotiation and a higher grants epoch. While a
bundled or paired router takes the conversation, the local runtime stays stopped:
Restart runtime then does not boot it, and registers the computer tools again
instead. Grants last
24 hours per healthy launch or explicit Restart, with no in-session renewal;
Restart is required after expiry. A killed/unclean ledger still refuses ordinary
launch: only explicit local Restart can reconcile it.

Push-to-talk captures locally and requests speech-recognition permission when an
utterance is first submitted. Recognition requires on-device support and never
falls back to cloud recognition. It gets the person's project names as hints
(`contextualStrings`): the folders of their coglet programs on this Mac and the names
of their coglets on Cogora, as the Console last read them since launch, at most 50 of
up to 40 characters. They are held in memory only and never logged. The online
transcription routes don't receive these names. A finalized local transcript publishes typed
`speech.start` and `speech.end` through `SurfaceSession`; raw PCM never enters the
control protocol. Speech/expression dispatches reach the bounded `RuntimeAction`
sink (`onAction`), installed by `ShellModel` on its single `FaceHost`. Speech uses
an explicitly selected installed English Apple voice (`AVSpeechSynthesizer.write`,
PCM only), then the existing `FacePlaybackSession` / `FaceSpeechSink` and
`EngineFacePlayback` speaker. No credentials, voice downloads or cloud fallback
are requested. Missing voices, malformed PCM and native failures fail honestly.
Actions stay pending in the real SDK ledger until played-back callbacks; synthesis
or scheduling alone never reports success. Expressions are applied to `FaceDriver`
before acknowledgement. No callback enters the ABI from an audio thread.
An action that was refused, cancelled or past its deadline shows in the Console's
events as an exception with its fixed error code.

The ADAPTER bounds outstanding native actions and speech items to 16, synthesis
to 1,920,000 samples / 4,096 native callbacks / 8,192 PCM frames, text to 4,096
UTF-8 bytes, sample rates to 8–48 kHz mono, and stream history to 4,096 records.
Exhaustion fails, never truncates speech or silently evicts closed-stream fences.
Playback retries the same frame under the sink's ten-second queue backpressure.
Barge-in, runtime stop/failure and native SDK cancellation synchronously stop
synthesis and playback, fence queued/late receipts, and close the current stream.
Only a fresh transcript or runtime start enables new output after a local stop.
Native transport tests use real Wasm/SDK/ABI plus controlled media callbacks;
installed-voice audibility, real microphone input, acoustic barge-in latency and
device failures remain the physical acceptance on `t_01a206030d60a354`.

**Fault boundary:** guest traps, runtime API failures, deadline/budget failures
and helper exits become UI `error`. Since S5a the WAMR runtime runs only in the
bundled universal `Contents/Helpers/cogletd` child, spawned with a clean
environment in the `0700` runtime directory and speaking the unchanged surface
protocol over a `0600` Unix socket (peer UID kernel-authenticated). Process-fatal
abort, SIGSEGV, OOM or C faults kill the helper, not `Softmax.app`: the exit
monitor/socket EOF halts speech and overlays, reaps the child and reports
`error` with no automatic relaunch. Restart closes all links, spawns a fresh
helper, reopens the WAL and establishes fresh surface authority (WAL/ledger
recovery stays fail-closed). Quit sends SIGTERM, waits briefly, then SIGKILLs
and reaps, so no daemon is orphaned. If `Softmax.app` itself dies without Quit,
the next launch reclaims the stale helper recorded in `helper/cogletd.pid` (only
a same-user `cogletd` already reparented to launchd) before taking `host.lock`.
`HelperCrashRecoveryTests` proves the crash path with a real SIGKILL.

The separate finite installed browser composition is packaged by
`scripts/build-helper.sh browser` as `Contents/Helpers/coglet-browser-host`
(`coglet-hub`'s `browser-installed-host` binary and feature). It does not enable
browser authority in the generic `coglet-hub`, and WAMR remains child-owned,
never linked into the Swift app. The build checks the strict JSON `--features`
contract on each thin executable before merging; releases check both universal
slices again. Apple Silicon universal/release builders therefore require
Rosetta to execute the x86_64 feature probe. Missing binaries, unsupported
architectures or invalid probes fail without replacing an existing helper.
Host-only CI uses the required prebuilt filename `browser-installed-host`;
release builds ignore that shortcut. Signing is inside-out with hardened
runtime, identifier `com.softmax.coglet-browser-host`, no JIT entitlements,
and per-slice signature readback. These packaging probes are not installed
browser execution, live provider custody or signed/notarized release acceptance.

`scripts/build-runtime-xcframework.sh` (at repository root) generates the C header
with pinned cbindgen, builds aarch64/x86_64 Apple static libraries, creates one
universal macOS slice and wraps it in an xcframework. Both architectures are
SDK-linked; only the runner architecture is executed. `RuntimeHostTests` executes
the real compiled speech guest, a compiled trap guest, and caught-panic/restart
paths on `macos-latest`. It does not prove x86_64 execution or physical speech.

## Try the shell

- In the Console window, Cmd+M minimizes it and Cmd+H hides Softmax.
- Softmax Console reopens with its last window size and place. Its page stores nothing on disk;
  Softmax keeps only the page's layout choices (the `coglet-console*` keys in `ConsoleLayoutStore`)
  under `consoleLayout` in the app's defaults.
- In the Console window, Cmd = or Cmd + enlarges the page, Cmd - shrinks it (in steps from 80% to
  150%) and Cmd 0 goes back to 100%. Softmax keeps the size under `consoleZoom` in its defaults.
- First launch opens **Welcome to Softmax**. Walk through microphone permission,
  Input Monitoring, then optional launch at login. OS requests happen only on
  explicit button presses. Denied permissions do not prevent finishing onboarding.
- The status menu opens the floating Face or Settings, displays the
  (currently offline) hub status, and quits the app. Face does not activate the app
  when shown; it can accept keyboard focus for accessible controls when clicked.
  Settings and onboarding do activate normally.
- Settings has four pages: General, Voice & Shortcuts, Permissions, and Connections & Advanced.
  General → **Show floating orb** enables an optional always-on-top 68-point orb,
  in addition to the menu bar. It defaults off and persists under `floatingOrbEnabled`.
  Click opens/closes a 408×548 chat panel; right-click opens its Voice tab.
  Dragging snaps to the nearest left/right visible-screen edge with a 16-point inset.
  Monitor removal rehomes it on the main display. A dragged spot is kept across restarts on that
  display; while the display is gone, a new launch uses the usual spot near the bottom right.
  Toggle off also hides the conversation.
  Babybear shows at every launch once onboarding is done, unless the orb is on; switching the orb swaps the two.
  **Show Babybear** / **Hide Babybear** in the menu bar and the command list bring it back and put it away, and
  a right-click on Babybear also hides it.
  The conversation's small menu clears the draft or hides the orb. Chat sending
  remains unavailable; runtime speech delivery uses the local ADAPTER above.
  Check for Updates opens the honest Updates placeholder; it does not claim that
  an update check ran.
- Microphone is checked with `AVCaptureDevice`; Input Monitoring with CoreGraphics
  listen-event access APIs. Refresh when returning from System Settings. macOS
  may require quitting and reopening after an Input Monitoring grant. A false
  Input Monitoring preflight is reported as **Not granted**, not an invented denial.
- Launch at login uses `SMAppService.mainApp`. Registration errors and the
  requires-approval state are displayed; there is no private launch-agent shim.
- Onboarding completion is stored under `onboardingComplete` in standard defaults.
  To replay it: quit Softmax, then `defaults delete com.softmax.app onboardingComplete`.

## Tests

```sh
# Portable pure-core tests; also works on Linux with Swift 6 installed:
swift test

# Native build, SoftmaxCoreTests, and SoftmaxUITests.testLaunchAndOpenSettings:
xcodegen generate
xcodebuild test -project Softmax.xcodeproj -scheme Softmax \
  -destination 'platform=macOS' -derivedDataPath build \
  -resultBundlePath TestResults.xcresult CODE_SIGNING_ALLOWED=NO
```

The macOS-only SwiftPM target `LocalSpeechInputTests` compiles the **actual app
source** through `Tests/LocalSpeechInputTests/LocalSpeechInput.swift` (a symlink).
Its test-only Objective-C fixture replaces Speech SDK methods in the xctest process
and invokes their original block signatures on background queues; it never asks
for TCC access or uses the microphone. A Swift-closure-only fake does not reproduce
the legacy Objective-C isolation thunk that caused the first-permission crash.
Run these regressions with production Swift 6 concurrency checking:

```sh
swift test -Xswiftc -strict-concurrency=complete --filter LocalSpeechInputTests
```

They cover authorized/denied completion, recognition final/error/partial callbacks,
and cancelled authorization/recognition callbacks against a fresh revision. They also
cover silence (an empty transcript, not a failure) and the choice of recognition language:
the Mac's first preferred language where it is recognized on device, else the default.
The fixture acknowledges actual callback return, and verifies background ingress
and main-queue cancellation. It is not compiled into the application.

The UI smoke launches the real app, clicks **Open Settings…** from onboarding
and checks all seven tabs. `--ui-testing` keeps onboarding fresh and suppresses
preferences writes; it does not grant or fake OS permissions. It does not click
permission-request or login-registration buttons, so CI never relies on TCC prompts.

`.github/workflows/softmax-mac.yml` runs these tests on `macos-latest` and uploads
`Softmax.app.zip` (preserving the bundle) and the native `.xcresult` diagnostics.
Core tests cover onboarding gates, valid/invalid transitions, interruption,
reconnection, error recovery, and permission mappings including unknown values.

## Layout

- `Sources/SoftmaxCore`: platform-independent value state machine and permission model.
- `Sources/SoftmaxApp`: main-actor SwiftUI/AppKit shell and OS permission adapters.
- `Tests/SoftmaxCoreTests`: XCTest via both SwiftPM and Xcode.
- `Tests/SoftmaxUITests`: one native XCUITest launch/Settings smoke.
- `project.yml`: XcodeGen app, framework and test targets; `Package.swift` exposes
  only the pure core for fast non-UI tests.

FaceMac supplies the small `AudioCapture` interface and a buffering adapter over the
Face lane's `FaceAudioKit` (mono PCM16 at 24 kHz, VoiceProcessingIO/AEC). There is no
second AVAudioEngine implementation. Queue failures and graph/device rebuilds cancel
the utterance instead of silently switching microphones. No connectivity or
speech-provider result is fabricated.

## Push-to-talk and runtime seam

After onboarding, hold **Right Option** in any app. The listen-only CGEventTap does
not swallow shortcuts. A non-activating HUD near the top-right menu bar displays
RMS input level and elapsed time; the status icon becomes a microphone. Release
moves to thinking and emits PCM. Under 250 ms is discarded. A press of 2 s or more that delivered
no sample at all shows the microphone notice, and the next press builds a new audio graph.
120 s ends the session without rearming until release. When the talk key is a modifier and another key goes down while
it is held (an accented character or a shortcut), the recording that this press started is discarded;
a reply that the press stopped stays stopped. Settings › Voice & Shortcuts records a key/chord (or standalone
modifier), persists the binding, and offers toggle mode, reset and optional start sound.
A denied/missing Input Monitoring grant opens Privacy; grant there and relaunch if
macOS requires it. Microphone and Input Monitoring settings links remain available.
Capture is local and can be exercised while the hub is offline.

`ShellModel.ptt.speechInput` is a **single-consumer**, bounded async stream of
`SpeechInput.utterance(Utterance)` and `.bargeIn(timestamp:)`. `Utterance.frames` is
mono Float32 PCM with per-frame sample rate and monotonic timestamp (system uptime,
seconds); `startedAt` and `endedAt` use the same timebase. Audio is buffered in memory,
not written to disk. `AudioCapture.stop()` synchronously drains the authoritative
session buffer; its bounded `frames` stream is for live observers only.

`ShellModel.configureRuntime` consumes the stream, performs on-device recognition,
and calls `finishSpeechInput(operation:)` after delivery/failure. `RuntimeSpeechPlayback`
begins `FacePlaybackSession` before synthesis, so pressing PTT during generation
also stops output before capture. A successful played-back completion returns PTT
to idle without invoking its cancellation hook. Stale operation IDs cannot end
a newer capture.

## Face host and speech output

Click Babybear for the unified conversation. The internal renderer test harness can launch with `--show-face`. Its nonactivating floating
panel joins all Spaces, remembers its dragged position, and clamps restored bounds
to a visible screen. Compact Face reduces it to an orb; Expand Face restores the
280-point panel. Escape cancels unsent capture and speech.
It never hides the panel. While another app has focus, global Escape observation requires
an existing keyboard-observation grant; no new permission is requested by Face.
**Hide Babybear** in the menu bar and in the right-click menu works without that grant.

The `FaceDriver` seam takes state and expression 0.1 values; the current spec has no
viseme payload. Reduce Motion removes scale motion and transition interpolation;
semantic mouth/eye changes remain visible. VoiceOver has a state label and native
buttons. Hiding suspends the render timer; expression expiry uses monotonic time.

The bear and its color scheme are two saved choices (`BearPreferences`), drawn
through `BearAvatarProvider`. The app bundles the ten BearKit models and eight
schemes; choose them in Settings → General, from the right-click menu on
Babybear or with **Next bear** in the command list. Babybear stays the default.
An unknown id, or a model or Metal that fails, draws today's Babybear and keeps
the saved choice. A bear that waits more than 12 seconds for an answer changes
to its long wait; Reduce Motion holds one still pose.

Runtime integration owns synthesis, grants, deadlines and action outcomes. Its
`RuntimeSpeechPlayback` feeds mono Float32 PCM through
`FacePlaybackSession`, using its fresh speech token for every frame and finish.
The manual `FaceHost.beginSpeech()` seam remains available for external callers.
`FacePlaybackSession` joins this
sink to PTT; replacing or stopping output fences old frames/completions. The sink
finishes only after native played-back callbacks, not after synthesis/scheduling.
It bounds queued audio to ten seconds, one second per frame and 512 pending
envelopes; the producer must backpressure rather than drop a failed frame.

`FaceTests` covers each state/expression, invalid inputs/expiry, replacement,
rendered completion and the local PTT stop path with a fake 4 ms audio stop clock.
This is **not** a hardware/acoustic latency measurement.
The UI test exercises compact/expand and Escape and attaches a
native panel screenshot to the `.xcresult` bundle.

## Real-Mac acceptance checklist (not proven by CI)

Use a consistently signed installed app on macOS 14+. Record OS/build, input/output
device, binding/mode and observations; do not infer acoustic behavior from fake tests.

- Deny microphone/Input Monitoring separately: no capture; Settings/onboarding links
  open the correct pane. Grant, relaunch if required, and retry. Revoke mid-session:
  capture/HUD stop; no utterance is delivered.
- Hold Right Option in another app: HUD appears without focus theft; meter reacts to
  speech, timer advances, icon changes. Release: HUD disappears, thinking + timestamped
  PCM. Left Option alone must not trigger; hold both Options and release Right first.
- Short tap (<250 ms): discard, no utterance. Hold past120 s: exactly one capped
  utterance, no restart while still down, release is harmless.
- Record a new chord in Settings, relaunch, verify persistence; reset to Right Option.
  Toggle: press/release stays listening; next press stops; autorepeat never toggles.
- Press to talk during actual Face playback: it audibly stops
  and runtime observes bargeIn before utterance. Confirm no late playback resumes.
- Verify voice processing/AEC on speakers and headphones with real acoustic samples;
  check default device changes, sleep/wake, secure-input/tap interruption, and quit
  during recording. Native compile/UI smoke does not prove these hardware behaviors.
- Start sound off/on behaves as selected; no recording indicator remains after cancel.

`PushToTalkTests` inject fake keys, audio and clock; no unit test requests TCC access.


## Development signing and microphone identity

`scripts/sign-dev.sh` adapts Companion's existing-identity approach. It uses
`SOFTMAX_DEV_SIGNING_IDENTITY` (a keychain certificate's 40-character fingerprint),
then the local ignored `.dev-signing-identity` pin, otherwise the sole available
code-signing identity. Multiple/no identities trigger a loud **ad-hoc fallback**:
that fallback cannot promise microphone permission continuity. An unavailable pin
fails closed, rather than silently changing identity. Keep the certificate and its
private key in your keychain; the script never creates or exports one. To deliberately
rotate, set the environment variable to the replacement fingerprint; expect a new grant.
Don't delete the pin during normal rebuilds. Release signing/notarization is separate.

### Manual two-rebuild TCC acceptance (Mac only, NOT verified on CI)

The Linux worker and ephemeral unsigned CI cannot prove persisted macOS TCC grants.
The automated fake-keychain tests prove selection/pinning and nested-signing order,
**not** permission survival. Run on a development Mac with an existing stable identity:

1. `security find-identity -v -p codesigning`; choose your certificate fingerprint,
   then `export SOFTMAX_DEV_SIGNING_IDENTITY=<fingerprint>`.
2. `bash scripts/build-dev.sh`; open the resulting app at the **same path** for every run.
   In onboarding allow Microphone. In Permissions confirm `granted`. Quit Softmax completely.
3. Save `codesign -d -r- build/Build/Products/Debug/Softmax.app 2> requirement-1.txt`.
4. Make a harmless source change, `bash scripts/build-dev.sh`, save the requirement
   as `requirement-2.txt`, reopen at the same path. Confirm `granted` with no prompt; quit.
5. Repeat another source change/build/open, save `requirement-3.txt` and compare all
   three designated requirements (`diff`). Confirm `granted` again without prompting.
   Record macOS version, certificate fingerprint, three requirements, and observations
   in the PR. This signing check alone does not prove actual audio capture; use the
   separate push-to-talk real-Mac acceptance checklist above.
6. Denial path: turn Softmax off in System Settings → Privacy & Security → Microphone,
   return to Permissions and refresh. Expect actionable denial copy, a Settings button,
   and no repeated request button. Restricted policy directs the user to their admin.
   Turn the grant back on and refresh (or relaunch as macOS requires).

### Bundle checklist

- Generate project; build app, embedded SoftmaxCore framework and FaceMac dependency.
- Preserve `Contents/MacOS`, `Contents/Frameworks`, Info.plist and resource structure.
- Verify `com.softmax.app`, `LSUIElement`, macOS 14 minimum and
  `NSMicrophoneUsageDescription` in the **built** Info.plist.
- Sign inner frameworks before the app; verify with `codesign --verify --deep --strict`.
- For distributable releases use the release pipeline's signing, entitlements,
  notarization, stapling, DMG and update checks, not these development scripts.
- The design owner selected native SF Pro, not Rubik/Overpass Mono (system mono for
  future code/shortcut labels). No bundled font files or new font license payload.
  This delta retains native symbol/material placeholders; `Design/` assets and
  `docs/cogent-design/softmax-app.md` are the design of record and win over these placeholders.

If the provider refuses the installed session's WebSocket upgrade with 401 or 403, the host writes a
`credential_rejected` startup record and the browser-work status names the provider route. This reports
a failed start. It is not an idle health probe.

## Computer Use

Settings → Permissions → **Computer Use** has one local switch for each kind of computer control. All
are off until the person turns them on, and no tool or guest can turn them. **Screen & Monitoring**
has `screen.capture`; **Mouse, Keyboard & UI Control** has `macos.ax_tree`, `macos.ax_query`,
`macos.ax_action` and `macos.step`; the other switches stay locked until their tools arrive.
The switch is separate from *Allow on-demand screen capture*, which turning it on does not change.
A screenshot leaves out Softmax's windows, password managers and windows marked private, is refused
while such a window is in front, and is sent to the model as a JPEG of at most 350 KB. At most 30 are
taken in 10 seconds.

Control steps need Accessibility and are not asked for one by one. While they run, a pill at the
bottom of the screen has a **Stop** button. With Input Monitoring, Esc twice also stops, and any use
of the mouse or keyboard pauses Softmax for two seconds. Stopping cancels the turn. Password and
authentication prompts, password managers, private windows, secure keyboard entry and Softmax's own
windows are never read or controlled. `annotate_elements` on `screen.capture` tags elements by id.

## Browser bridge (S4a native half)

`BrowserHost/Sources/SoftmaxBrowserKit` (framing, trust, private socket, host relay) is compiled into the
app and into `Contents/Helpers/SoftmaxBrowserHost`, the native messaging helper Chromium spawns.
`Sources/SoftmaxApp/Browser` holds the adapter (`BrowserBridgeAdapter`), unconditional native consent
(`NativeBrowserConsentPresenter`), the manifest installer and the Connected Apps section in Settings › Connections & Advanced.
The normative contract is `spec/capabilities/browser-mcp-macos.md` section 1.

Native setup may probe `extension.status` and, only from a local-only person-click
control with native confirmation, use `enableExtensionFromPersonClick()` (proposed
ADR-0082). Neither is a model tool. The enable changes only the extension's own
switch, never browser pairing, task ownership, Stop or site/data permissions.
No UI is wired to it here. Until a qualified extension advertises `can_enable: true`,
setup UI must offer manual toolbar/update steps, not one-click enable. Fixed
disabled error reasons require `context.disabled_reasons: true`; old responses
remain valid. Run portable envelope/value tests on Linux with
`python3 apps/softmax-mac/scripts/test_extension_control_portable.py` in the Linux
Swift builder; the consent/transport tests still need native XCTest.

- Transport: 0600 Unix socket plus 0600 per-session token in the 0700
  `~/Library/Application Support/Softmax/run/`. No TCP. The app listens only while a browser is paired.
  The helper verifies the app's code signature (same Team ID, identifier `com.softmax.app`) before sending
  the token; the app verifies the peer UID and the helper's running code signature (identifier
  `com.softmax.browser-host`, same Team ID, audit token). The helper verifies its Chromium parent and
  `argv[1]` against `BrowserTrust.release`.
- Fail closed: every `BrowserTrust.release` entry has `teamID: nil, extensionID: nil` until real values
  exist, so no manifest is installed and no connection is accepted. Fill them only from a real store
  listing and `codesign -dv` of the real browser; never guess.
- No `browser.eval` for guests (the planner's `browser.add_script` asks with all of its code, ADR-0073), no file for a page unless the person chose it on the extension's card (`browser.attach_file`, ADR-0075), no `confirm_mode`, no guest-visible authorization field. `browser.commit` is two-phase:
  private `browser.prepare_commit`, then the native consent card (default button is Cancel), then
  `browser.commit` carrying the extension-issued nonce. Kill cancels in-flight requests, dismisses the
  card, purges screenshot frames, tells the extension and emits `browser.stopped`.
- What is switched off stays apart up to the reply: the whole extension (`extension_off`), one
  thing it may use (`bookmarks_off`, `history_off`, `cookies_off`, `scripts_off`; unknown/older refusals keep `turned_off`) and "Let Softmax finish tasks in Chrome" (`press_off`). For the
  first, and for a window that can't be moved without Accessibility access, a floating card tells
  the person once per turn (`BlockedNotice.swift`). The Accessibility card opens its exact
  System Settings pane only on a native button click, then waits up to 120 seconds for macOS
  to confirm access. It resubmits only the person's original words as a fresh request.
  Stop, a new turn, disconnect and timeout discard that continuation. No tool call is replayed.
  Extension recovery requires advertised native-enable support; older extensions get manual
  guidance. Existing action consent cards are unchanged.
- `browser.history` and `browser.cookies` each ask with one card per task. The app sends the private `browser.prepare_read` first, so
  nobody is asked while that data is off in the extension. The answer, yes or no, is held here until the task
  ends or Stop, because the extension cannot know it.
- Setup: at launch, and when it becomes active, a team-signed app pairs with Google Chrome by itself if
  Chrome is installed and the person has never turned it off (ADR-0056). That installs the native host
  manifest, and Settings shows "Waiting for the Softmax extension" until it connects. Softmax
  can then use the sites that the person allows in Chrome, except blocked ones (ADR-0060). Unsigned builds never pair. The extension's setup page links to `softmax://connect/chrome`, which only
  opens this settings section and never turns a browser on. After each connection the app sends one fixed
  `browser.tabs` read, so the extension can show that it is connected. It also starts polling
  `extension.status` for the companion icon (display only), in no fixed order with that read. The same read tells the
  extension whether to note where the person is looking ("Know what I'm looking at" in Settings, ADR-0063). `BrowserTrustEntry.storePage` stays
  nil, which hides "Get the extension…", until the Chrome Web Store page is live.
- `BrowserBridgeProtocolTests` covers the above with injected code-signing verifiers. Real
  Security.framework validation needs a signed build and is a release gate.

### Paired conversations and platform Face Presence

Final on-device ASR and conversation **Send** go to the paired router when one
is saved. Only confirmed unpaired input uses the app's local runtime; unreadable
destination storage fails closed, including before device identity loads. A paired router that is
old or offline reports failure; turns are never queued, retried or redirected
locally. Barge-in, Face dismissal and sign-out retire output and cancel the turn.
Speech replies use the shared FaceHost synthesis/playback queue; mood uses its
FaceDriver, including the floating Babybear projection.
Conversation playback buffers up to 64 chunks and admits the next only after
native playback completion. Send reports delivery refusal, not just task creation;
busy, stopped or stale-generation local runtime submissions are refused.

The app-private transport is separate from frozen `coglet/hub/0`: authenticated
QUIC ALPN `softmax/conversation/1`, one bidirectional stream per connection,
4-byte big-endian JSON length (1–16384 bytes). Client sends
`{"type":"hello","versions":[1]}`, server selects
`{"type":"selected","version":1}` before any turns. Unsupported versions fail
closed. Both endpoints pin the peer's iroh identity; this is conversation
presentation only and grants no runtime action, tool or provider authority.

Messages are tagged by `type` and correlated by `turn_id` (1–128 ASCII letters,
digits, hyphens or underscores):

- `conversation_turn`: `text` (1–4096 UTF-8 bytes), `turn_id`, `source` (`voice` or `text`).
- `conversation_cancel`: `turn_id`. Cancels only that active turn.
- `speech_reply`: `turn_id`, `text` (1–4096 bytes), `chunk` (contiguous from 0,
  at most 64), `final_chunk` (boolean). Text is synthesized locally.
- `face_mood`: `turn_id`, `name` (`neutral`, `listening`, `thinking`, `speaking`,
  `happy`, `concerned`), `intensity` (0–1000), `duration_ms` (0–60000).
- `conversation_error`: `turn_id`; terminates the active turn visibly.

A `face_mood` with any other `name` shows the nearest of these (neutral when
nothing is close) and never ends the reply.

Only the current turn can render; late chunks/moods after cancellation or a
connection loss are discarded. Reconnection negotiates afresh and never replays.
Routers serving only frozen Router 2.0/2.2 still enroll and mint supported tokens,
but do not advertise conversation support. No frozen protocol version changes.

Version 2 (`hello.versions` `[1,2]`; the host selects the greatest) adds streamed
speech: `speech_audio` (`turn_id`, `chunk`, `seq`, base64 24 kHz mono `s16le`
`pcm` of at most 4800 decoded even bytes, `final_audio`, `final_chunk`) and
`turn_done` (`turn_id`). Version 1 peers get `speech_reply` text only. The
canonical wire, Base64 codec and 1 s keep-alive / 4 s idle QUIC config are
`coglet_proto::conversation`; `softmax-hub-link` re-exports them.

Version 5 adds the words of a reply beside its audio, and lets the app ask for words
only. `speech_caption` (`turn_id`, `chunk`, `text` with `speech_reply`'s limits) precedes
the first `speech_audio` frame of its chunk. `reply_mode` (`audio` boolean, app to
router, default true, per connection) makes the router send `speech_reply` alone and
skip speech synthesis while false. It takes effect at the next chunk.

Version 6 adds the unread updates themselves. Each `presence_update.pending_updates` entry
may list `items` (newest first, at most 16, each an `id` and `text` of 1 to 512 bytes);
`count` can be higher when a frame has no room for all of them. `dismiss_domain_updates`
(`domain`, 1 to 16 `ids`, app to router) drops those updates without a reply, and the
router answers with a new `presence_update`.

Version 10 adds what a turn is doing before it has words. `turn_progress` (`turn_id`,
`step`: `thinking`, `searching`, `reading` or `working`) is sent when the router's runtime
starts such a step, at most every 250 ms, and carries nothing else. It holds until the next
one, words, `turn_done` or `conversation_error`. A turn that another coglet answers is only
known to be `working`. `face_mood` names then come from `MOODS` in
`coglet_proto::conversation` (emotions and gestures, any number of them in one reply). For
older versions the router sends the listed name's fallback among the six above.

With a version 9 router the icon of the place in front carries a small Softmax mark while
the router lists a live connection there: a registered app or game, or a connected page. An
ordinary app keeps its own icon without the mark, and older routers show no mark. The mark
means connected, not permitted.

The app in front shows its unread updates as text bubbles above Babybear: the newest three,
each with a close button, and the rest in a stack that opens on click. Other apps show a dot
until their icon is clicked. Clicking a bubble opens the app's updates as a reply. An older
router sends no text, so one bubble gives the number of updates, and closing it only hides it.

Replies are text unless voice is switched on. Clicking Babybear offers two independent
switches, saved as `voiceReplies` (default off) and `textReplies` (default on). While
the default output device is muted or at zero volume, voice replies show as text even
with text replies off. Switching voice off stops the current speech and shows the rest.
A version 1 to 4 router that sends audio only cannot be shown as text, so the bubble
says that instead. The same rules cover local runtime and realtime provider replies.
A voice command handled on this Mac is never spoken. Its confirmation follows these
switches, but when it fails (no single match, or the app or computer would not open) the
answer shows even with text replies off.

The **System** plugin (Settings → Plugins → Volume and quitting apps, off by default) gives Babybear two tools.
`system.battery_disk` takes no arguments and only reads: `battery_percent`, `charging`, `on_mains`,
`minutes_left` or `minutes_to_full` when macOS has an estimate, and `disk_free_bytes` and
`disk_total_bytes` of the startup disk. A Mac without a battery has no battery fields, and
`unreadable` names what macOS did not say. It uses IOKit power sources and URL volume capacity,
needs no permission or entitlement, and returns no names, paths or serial numbers.

`system.volume` is the Mac's own output volume and mute, for sound from any app. With no arguments it reads
`level` (0–100) and `muted`; either argument sets that value, and the answer is the state
afterwards. An output without software volume, as with many HDMI and display speakers,
answers `NoVolumeControl` and nothing is changed. It checks CoreAudio for writable output controls before applying either requested
setting, and reads the resulting state from the same captured output device. Read-only
or absent controls are refused even when the device reports ordinary numeric settings.
It asks no other app and captures no audio, so it needs no new macOS
permission or entitlement. A turn that has read a web page, the calendar or an account
can use neither tool.

The **Windows** plugin (off by default) gives Babybear `window.arrange`: the focused window of the
frontmost app other than Softmax goes to the left, right, top or bottom half of its screen, fills it,
or is centred. It uses the existing Accessibility permission
([details](../../docs/design/softmax-mac-plugins.md#windows-window-arrange-kind-adapter)).

The hub side is `coglet_hub::face_presence`: `FacePresenceService` serves the one
paired device on any caller-owned iroh endpoint, and `FacePresenceHost` is the
standalone loopback host. While the app's conversation stream is live the Face
is a durable `presence` member (`face_present`); an abrupt app kill evicts it in
about 4 s. A hub runtime then calls `speak`/`mood`/`finish_turn`/`fail_turn` for
proactive turns, or `probe_tts` for a platform TTS probe (`409 CONFLICT` when
the app is busy). Speech streams from `coglet_llm::pcm_synthesizer`
(`gpt-4o-mini-tts`, 24 kHz `s16le` PCM) with the key resolved through the
broker secret store; unconfigured or failing-before-first-audio TTS falls back
to `speech_reply`. The app plays proactive turns only when idle (not onboarding,
listening, thinking or speaking) and otherwise cancels them. There is no HTTP
companion bridge; the old `softmax-conversation-bridge` was removed.

Targeted checks: `cargo test --locked -p softmax-hub-link --tests` and
`swift test --package-path apps/softmax-mac --filter HubConversation`
(on macOS), plus `cargo test --locked -p coglet-hub --test face_presence`. The Rust
tests exercise real QUIC/helper pipes, including version/pin refusal and no replay.

### Hands-Free (opt-in)

Audio Settings offers a session-only **Hands-Free** switch on the existing
OpenAI Realtime and Gemini Live routes. Push-to-talk remains the launch default.
The microphone stays open through replies; local energy segmentation commits
utterances using the existing provider protocol. VoiceProcessingIO must be
available: unsupported routes/devices fail closed rather than capturing without
AEC. Reply audio and the microphone share the same AEC graph.

A persistent microphone badge on Babybear/the floating orb and a menu-bar dot
identify live capture. Press the configured talk key or Escape, or choose **Stop
Hands-Free** in the menu, to close the microphone immediately. Input Monitoring
is required so the global stop key is available. Sleep, route changes, disconnects,
errors and hiding the app stop the mode; they never silently resume it.

Capture-mode transitions orderly-close/reopen the installed speech runtime,
retiring its old work/grant epoch and sibling adapter custody before publishing
exactly one ADR-0010 marker and new grants. This is not a history reset. The
separately installed browser-work provider mode is not changed or supported by
this switch. A router using transcription-only text turns (rather than delegating
live voice to the Face runtime) currently refuses this opt-in: its stopped local
runtime cannot publish the required capture marker. No new vendor routes, cloud
fallback, entitlements or permissions are introduced.

### Rich face presentation (conversation v10)

Version 10 is version 9 (`place_presence` included) plus rich face names. The Mac
helper offers `[1,3,4,5,6,7,9,10]`, within the eight-version Hello bound: v8 only
adds `site_presence`, which the app does not show, so a v8 router selects v7. A
router must select v10 before sending rich names. Older routers negotiate their
existing version and send the six legacy names.

The Mac does not display v10 `turn_progress`. The helper consumes it, so it never
opens or ends a turn, and the app ignores it if it arrives anyway.

`face_mood.name` is nonempty text of at most 64 UTF-8 bytes. It is presentation
only: unknown names use `BearBehaviour.resolve` and never terminate a reply.
The bundled Babybear library's names are passed through unchanged when present;
otherwise the shared fallback table supplies a near mood (idle if none matches).
One-shot names in `BearBehaviour.gestures` temporarily overlay the current mood,
then restore it at their bounded lifetime; replacing a mood during a gesture
updates what returns. Mood expiry continues underneath gestures. Speech state
and playback amplitude are independent of both. Existing visibility, Reduce
Motion, Low Power Mode and frame scheduling remain unchanged.

The adapter's `app-face.expression` and generic expression action remain the
six-name legacy projection; the conversation presentation name is not a new
adapter authority or a change to those frozen contracts.
