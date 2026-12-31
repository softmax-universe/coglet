# Releasing Softmax for Mac

## Trust and credentials

The public repository is `softmax-universe/coglet`. Release builds use Developer ID
Application team **Z7589R323Y** (David's existing team), certificate SHA-1
`333D6D009F5B83C7CBB1C21439F7A34F3C070ECD`. Discovery found no Softmax-org
Developer ID in accessible AWS secret stores; this is the same certificate as Baby
Bear, **not** its update key. A valid leaf alone does not prove notarization; the
release job must pass every Apple check before publication.

Actions secrets of the environment `softmax-mac-release` (never commit their values). The
environment allows the branch `main` only, so no other branch, tag or pull request can read them.
Don't keep them as repository secrets too: every workflow on every branch could read those.

| Name | Purpose |
| --- | --- |
| `SOFTMAX_MAC_CERTIFICATE_P12` | Base64 P12 containing the pinned leaf and private key |
| `SOFTMAX_MAC_CERTIFICATE_PASSWORD` | P12 password |
| `SOFTMAX_MAC_ASC_KEY_ID` | App Store Connect API key ID |
| `SOFTMAX_MAC_ASC_ISSUER_ID` | ASC issuer UUID |
| `SOFTMAX_MAC_ASC_PRIVATE_KEY` | Matching ASC P8 private key |
| `SOFTMAX_MAC_TEAM_ID` | Must equal Z7589R323Y |
| `SOFTMAX_MAC_PROVISIONING_PROFILE` | Base64 Developer ID profile authorizing `Z7589R323Y.com.softmax.app` and the pinned certificate |
| `SOFTMAX_MAC_SPARKLE_PRIVATE_KEY` | Sparkle base64 32-byte Ed25519 seed |

The signing P12/password were sourced from the existing MacBook `~/.bb-signing/`
backup; notarization uses the existing ASC key selected by
`~/.appstoreconnect/asc.env`, independently validated with `notarytool history`
before provision. The initial app-specific-password probe failed; it is not used.
Do not export other identities or rotate shared Apple credentials for this app.
Keep the Ed25519 backup in `token-broker` as approval-tier
`user/coglet-sparkle-signing-key` (`SPARKLE_PRIVATE_KEY` and `SPARKLE_PUBLIC_KEY`)
and/or Nexus Secrets (`company/COGLET_SOFTMAX_MAC_SPARKLE_ED25519` with JSON fields
`private_key` and `public_key`). For routine provisioning, recover the current key
there and verify its public half against `Info.plist` and `release_policy.py`.

For an intentional rotation, update both public pins in one reviewed PR. Update
`SOFTMAX_MAC_SPARKLE_PRIVATE_KEY` to the matching seed after the PR merges and before
starting the next release. Use the existing Apple Developer ID for the rotation
release and verify the new DMG before sharing it with users. Retire the superseded
backup after checking its consumers.

Only the release job receives signing secrets; pull-request proof jobs use disposable
update keys. The temporary keychain and P12 are removed in `finally`, and the prior
keychain search list is restored. GitHub masks Actions secrets; scripts must not
print secret-bearing subprocess arguments or errors. Hosted ephemeral runners are
intentional; do not send private signing material to untrusted self-hosted runners.

## Entitlements and runtime

`release.entitlements` contains exactly:

- `com.apple.security.device.audio-input`: microphone capture under hardened runtime;
  macOS TCC consent and `NSMicrophoneUsageDescription` are still required.
- `com.apple.security.device.camera`: camera capture for locally enabled adapters; macOS TCC consent is still required.
- `com.apple.security.automation.apple-events`: locally enabled automation, and music control, which is on by default; macOS AppleEvents consent is still required.
- `com.apple.security.personal-information.calendars`: the Calendar plugin, which is off by default; macOS TCC consent and `NSCalendarsFullAccessUsageDescription` are still required.
- `com.apple.security.network.client`: outgoing iroh/QUIC relay and peer connections.
- `com.apple.security.network.server`: incoming iroh peer/QUIC traffic.

The app is not App Sandbox enabled: the two network entries document intended
network capabilities and apply if sandboxing is introduced; they do not restrict
an unsandboxed app. No JIT, unsigned executable memory, get-task-allow or library
validation exemption is granted to the outer app. Only the isolated
`Contents/Helpers/SoftmaxOverlayWorker` receives `com.apple.security.cs.allow-jit`:
JavaScriptCore's supported JIT is confined to this fresh, short-lived helper,
never the app process. The helper is hardened and signed with identifier
`com.softmax.overlay-worker` under the same Team ID as the app. Release readback
rejects a wrong helper identity, missing hardened runtime, extra helper
entitlements, or JIT granted to the outer app. Its Seatbelt profile denies files,
network, fork/exec, signals to other processes, Mach service lookup, IOKit opens,
POSIX shared memory and preference/sysctl writes before admitting guest input.
Startup probes fail closed on file, TCP/UDP, spawn, signal and service-lookup
policy failures. The parent samples physical footprint every millisecond and
kills at 64 MB / 50 ms for sketches (256 MB / 500 ms for figures); these are
watchdog thresholds, not a kernel-enforced heap limit or a zero-overshoot promise.
For Developer ID releases only, `release.py`
requires and embeds the CMS provisioning profile and adds its exact authorized
`com.apple.application-identifier` and `com.apple.developer.team-identifier` to
the outer app signature. The application identifier is the private default Data
Protection Keychain access group; no explicit shared Keychain group is enabled.
Team, prefix, bundle ID, expiration and pinned certificate are checked before
signing. The profile is ASC `MAC_APP_DIRECT` ID `9LA27AHTVY`, bundle registration
`F5QWV5467H`; the existing certificate is reused, not rotated. Ad-hoc builds keep
only the three base entitlements and cannot prove production Keychain access.
See Apple's [TN3137](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains).
All embedded Mach-O code, then nested bundles,
then the outer app are signed inside-out with `--options runtime --timestamp`.
This includes every code leaf in `Contents/Helpers/` (the current hub transport
is named `softmax-hub-link`, not the older `HubTransport`) and Sparkle's nested
framework, app, and XPC bundles. The release rejects missing required helpers,
escaping code symlinks, or ambiguous main-executable aliases. After deep/strict
verification, each code object is independently verified in every architecture
against the signing certificate, hardened runtime, Team ID, identifier policy,
and exact permitted entitlements. Only the overlay worker receives JIT.
`--deep` is used for **verification only**, not for signing. Project generation
remains unsigned for ordinary CI and development; do not alter development-only
`build-dev.sh` / `sign-dev.sh` to implement release signing.

## Browser identity

Required invariant: only the exact canonical publisher extension origin and a
browser satisfying its pinned Apple code-signing requirement may connect. The
browser being paired and not turned off (ADR-0056), same-UID checks, host/app signatures, private socket token and consent remain
mandatory. Other browsers stay disabled until their identities are verified.

Chrome's publisher supplied the public SPKI key from the Chrome Web Store draft
item's Package > View public key. The draft package came from main `8010f503`;
it has not been submitted for review or published. `extension/manifest.json`
in [chromelet](https://github.com/softmax-universe/chromelet) records that public key, SHA-256
`2ad5dd6d199818f3adaa168ad5d99a4fa3376766c9cfeef8252fa1fbe6c8201f`.
SHA-256(DER)[:16], mapping hexadecimal nibbles to a-p, gives
`cknfnngnbjjibipdknkkbgiknfnjjkep`. The Dashboard item ID should equal that
derivation (the publisher supplied the key, not a separate Dashboard ID readback).
This stable draft identity requires neither public publication nor a sideload.

The pinned vendor is `com.google.Chrome`, Team ID `EQHXZ8M8AV`, independently
read from the Mac mini's installed Developer ID Google LLC signature. Arc, Brave,
Edge and Vivaldi retain nil pins. Identity configuration is not signed five-browser
acceptance or store availability; do not claim either from the policy tests.

Suggested mechanism: run `python3 -m unittest discover -s apps/softmax-mac/scripts/tests -p test_browser_release_identity.py -v`
to derive the ID from the copied manifest key and check the release table, then run
`BrowserBridgeProtocolTests` on macOS to exercise the real host trust policy with
injected signing checks (matching pins, wrong origin, wrong vendor/team). Real
Security.framework/signed-browser physical acceptance is a separate owner/gate.
See Chrome's [manifest key documentation](https://developer.chrome.com/docs/extensions/reference/manifest/key).

## Local development Hub identity (Debug only)

Run `bash apps/softmax-mac/scripts/build-dev.sh`, then open the printed app path.
`sign-dev.sh` uses the selected stable developer certificate or its explicit ad-hoc
fallback; neither path claims production Data Protection Keychain entitlement.
Debug builds instead use the **Development identity** store (labelled in Settings > Hub) at
`~/.softmax-development-hub/` (directory 0700, identity/enrollment files 0600).
This is an unencrypted, disposable, local developer identity, not a production
credential store. Use only test routers. POSIX owner/mode checks are not a
security boundary against other processes running as your user, nor a guarantee
against user-configured extended ACLs. For disposable automated native proof, set
`SOFTMAX_DEVELOPMENT_HUB_DIRECTORY` to a fresh private directory; this override
is compiled only in Debug and still uses the real store/transport, not preview
mode. `HubDevelopmentUITests` creates and removes its own namespace. It never reads, copies or migrates the
production Keychain or production enrollment preferences. Release builds compile
out this backend and select the unchanged `KeychainHubStore`: Data Protection
only, AfterFirstUnlockThisDeviceOnly, non-synchronizable, no legacy fallback.

The developer store preserves identity across rebuilds/relaunches, refuses key
replacement and insecure/symlink storage, and fails closed on corrupt identity or
an enrolled device whose identity is missing. Sign out explicitly to remove that
development identity/enrollment; it does not revoke router-side authorization.
Never delete identity alone to repair enrollment. Invitations are not persisted.

For manual local mock enrollment, build `cargo build --locked -p coglet-mock
--example hub`, copy the public device ID from Settings > Hub, and start
`target/debug/examples/hub DEVICE_NODE_ID` with stdin held open. Its single stdout
JSON line is private bootstrap material, not a log. In **Pair router… > Developer:
manual router address**, enter its hub ID, addresses and invitation, plus a test
name. Do not paste invitations into bug reports. Sending `d` to the launcher's
stdin closes the **hub side** of the active connection while preserving enrollment;
the app must become offline and reconnect with the same public ID. EOF stops the
mock. `HubNativeConnectionTests` exercises this fault and persisted development
identity; `DevelopmentHubStoreTests` checks storage isolation/fail-closed behavior.
The opt-in `HubDevelopmentUITests` launches the real app without `--ui-testing`,
uses the Copy device ID and manual pairing controls, drops the hub-side QUIC link,
and verifies reconnect plus the same public identity after app relaunch. Its
macOS UI test runner must be locally ad-hoc signed and allow both network client
and server in its **test-runner** sandbox, because it launches the mock server.
Do not change production app entitlements for this harness. Native result bundles
and bootstrap output can contain identity/invitation material; keep them private
and share only redacted logs or collapsed-identity screenshots.

## Managed receiver helper

The app-owned `Contents/Helpers/cogletd` remains `softmax-runtime`, requiring
RuntimeHost supervision descriptors. It is not a standalone router receiver.
`Contents/Helpers/coglet-router-receiver` separately packages the production
`cogletd --router-service` entry point with `native-engine` and `device`, no
fault-injection features, and signing identifier
`com.softmax.coglet-router-receiver`. Release verification checks both CPU slices
and their exact feature contract; development signing uses the same inventory.
The GUI smoke artifact stages this binary under its Cargo name `cogletd`, distinct
from the app runtime's prebuilt name `softmax-runtime`.

The retired RC16–RC20 retained-Keychain launcher is no longer bundled.

## Workflow and proof

`.github/workflows/softmax-mac-release.yml` releases a tag `softmax-mac-v*` whose commit is on
main. Pushing the tag releases nothing by itself; start the workflow on `main` and name the tag:

```sh
gh workflow run softmax-mac-release.yml --ref main -f tag=softmax-mac-vX.Y.Z
```

Accepted versions: `softmax-mac-vX.Y.Z`, optionally `-rcN` or `-betaN`.
`CFBundleVersion` is the monotonically increasing workflow run number (never rename
this workflow/reset its counter without a migration); display version comes from
the tag. Universal arm64/x86_64 archive targets macOS 14+. Sparkle framework and
tools are pinned to 2.10.1; the tools tarball is SHA-256 checked.

1. Build the universal helpers with `prebuild-release-helpers.sh`, then generate
   the Xcode project and archive with signing disabled. Xcode's helper phases
   reuse that output and still verify and install every helper.
2. Configure bundle version and production-channel marker, sign inside-out, then
   run `codesign --verify --deep --strict --verbose=2`.
3. Submit a ZIP of the app with `notarytool submit --wait`, require **Accepted**,
   staple and validate the app, and assess the executable with `spctl`.
4. Build `Softmax-X.Y.Z.dmg` with create-dmg and Applications drop link. Use
   `apps/softmax-mac/Design/DMG/background@1x.png` when available, 660×440 content,
   app at (180,230) and Applications at (480,230), matching the design record.
   Native proof exercises Finder layout scripting; visual inspection remains useful.
5. Sign the DMG, notarize it separately, staple and validate it, and run
   `spctl -a -vvv -t open --context context:primary-signature`. Apple documents
   this DMG policy in [Testing a Notarised Product](https://developer.apple.com/forums/thread/130560);
   `-t install` is the PKG policy, not the DMG gate. Both app and DMG signatures must verify.
6. Run actual Sparkle `sign_update` and `generate_appcast`, validate XML/version/
   URL/length/signature fields, then use `sign_update --verify` on the generated
   enclosure signature. Sign the feed itself with Sparkle 2.10.1's signed-feed
   format and independently verify both its Ed25519 signature and the enclosed
   archive signature against the expected public key. Publish only after every
   check passes.

First production proof: create tag **`softmax-mac-v0.0.1-rc1`** on the independently
reviewed/green commit, push it and start its release. The release is a prerelease; download its DMG,
appcast and `verification.json`. The workflow log must show `Accepted`, successful
stapler validation, strict codesign verification and **Notarized Developer ID**
Gatekeeper acceptance. Do not equate an uploaded DMG with those checks.

Each Mac change merged to main also runs a real archive → ad-hoc signing → DMG → Sparkle interoperability
proof without secrets. `workflow_dispatch` with `adhoc=true` repeats that path,
uploading **Softmax-adhoc-proof** artifacts only, never a release or stable feed.
Ad-hoc output is explicitly non-notarized and unsuitable for end-user distribution;
it cannot satisfy Developer ID acceptance. There is **no automatic fallback** when
production secrets/notarization fail. If signing credentials become unavailable,
file the single specific credential ask described in the task, then use this
explicit proof mode while leaving production closed.

To release main without pushing a tag by hand, dispatch the same workflow on `main`
with `cut_rc=true` (leave `adhoc=true`). It runs the proof on the chosen commit, tags it
as the next RC, then starts the signed release of that tag. `commit` names the main
commit to release, and defaults to the newest, which usually has no finished Mac run yet.
The cut refuses a commit that:

- is not on main, or is in an earlier release;
- has no passing Softmax Mac deep run with all of its Mac jobs. Dispatch
  `softmax-mac-deep.yml` on `main` to get one; merges to main can continue meanwhile;
- has different workflow files from main. GitHub does not let the workflow token tag it.

A cut that an app or bot starts, such as the lane that looks after the Mac app, is also refused if
any release was started in the last 24 hours, failed ones included. People have no such limit.
The checks run again just before the tag is made, so re-running a part of an old cut can't skip them.

Nothing is tagged if the proof fails. A stable version still needs a person, who pushes its tag
and starts its release as above; an app or bot can only cut.

```sh
gh workflow run softmax-mac-release.yml --ref main -f cut_rc=true -f commit=FULL_SHA
```

Portable checks:

```sh
python3 -m unittest discover -s apps/softmax-mac/scripts/tests -v
```

The separate `softmax-mac.yml` workflow compiles Swift and runs selected unit
tests on main after each merge. The release proof exercises the production archive/signing
layout with ad-hoc identity, but only a release run proves Apple notarization.

## Updates

The menu and Settings Updates tab share one `SPUStandardUpdaterController`.
Automatic checks default **off**; users can opt in. UI tests, local development
and ad-hoc builds never start the updater or make update requests. Only the
`developer-id` release marker enables it. EdDSA signatures are mandatory via the
pinned `SUPublicEDKey`. The app additionally rejects feeds unless Sparkle reports
successful feed-signature validation; an unsigned feed is not a fallback.

Installation/relaunch handoffs are deferred while microphone capture, queued
native playback, or app sound cues are active. The updater rechecks activity
before resuming; AppKit termination also rechecks audio to cover a new turn
between the Sparkle handoff and the quit request. The normal runtime shutdown
custody remains authoritative once termination proceeds. `SignedUpdateVerificationTests`
and `UpdateDefersDuringAudioTests` exercise the real delegate dispatch and deferral
policy in the native app test target. Portable release policy tests do not prove
Apple notarization or a real installed update.

Stable feed:
`https://raw.githubusercontent.com/softmax-universe/coglet/refs/heads/softmax-mac-updates/stable/appcast.xml`

Every release also carries its immutable appcast pointing to that release's DMG.
RC/beta tags never replace the stable feed. Both feeds are files on the
`softmax-mac-updates` branch, because GitHub locks a published release's assets.
`apps/softmax-mac/scripts/publish-feed.sh` commits the signed appcast there, reads it back, byte-compares
it, and refuses to replace a newer build. If only that step of a release failed, run the
script by hand with that release's `appcast.xml`. GitHub may serve the old feed for about
five minutes. Do not delete the branch. RC31 and earlier carry a stable-feed address on a
release that was never published, so they need one update by hand or the preview feed.
The feed is public and needs no GitHub credentials in the client. Before the first
stable release, the stable-feed URL is intentionally unavailable; RC users can
manually test their release's appcast but are not silently enrolled in a beta feed.

### Following every build (opt-in preview feed)

Every release, including RCs, also advances the public preview feed at
`https://raw.githubusercontent.com/softmax-universe/coglet/refs/heads/softmax-mac-updates/preview/appcast.xml`.
A Mac follows it only after its user opts in with Softmax quit:

```sh
defaults write com.softmax.app SUFeedURL -string \
  'https://raw.githubusercontent.com/softmax-universe/coglet/refs/heads/softmax-mac-updates/preview/appcast.xml'
defaults write com.softmax.app SUEnableAutomaticChecks -bool YES
defaults write com.softmax.app SUAutomaticallyUpdate -bool YES
defaults write com.softmax.app SUScheduledCheckInterval -int 3600
```

Softmax then checks hourly, downloads a newer build, verifies the same feed, archive
and Developer ID signatures as a stable update, and relaunches itself. On either feed,
turn automatic installs on in Settings, under General > Updates, with **Install updates
automatically** (off by default; automatic checks must be on). With automatic
installs on, the relaunch waits until Softmax has been out of use for 60
seconds: no turn, audio, pending send, open menu or focused window. The build being replaced
decides this, so the first update away from RC30 or earlier still waits for a quit. Quitting, or choosing
**Update Available…** in the menu, installs it sooner. To leave the preview feed, delete those four keys.

### Isolated installed-update acceptance (RC2 or later)

Use Sparkle 2.10.1's existing **per-user `SUFeedURL` preference**, not a modified
signed bundle or a new beta channel. The pinned upstream
[`SPUUpdater.m`](https://github.com/sparkle-project/Sparkle/blob/2.10.1/Sparkle/SPUUpdater.m)
`retrieveFeedURL:` checks this preference before the bundle's stable feed; its
startup warning explicitly permits `defaults write` for testing. Softmax supplies
no feed delegate override and does not clear this preference. RC2 already uses
this updater path, the production public key and the `developer-id` marker, so it
can be the **prior** app (version `0.0.1-rc2`, build `8`); it is NOT the integrated
runtime/router/Face candidate. Select a newer immutable successor RC whose source
contains all integration merges and whose verified bundle build exceeds `8`.
Use that newer release's immutable `appcast.xml` as the acceptance feed. No stable
feed publication or special mutable test-feed release is necessary.

The physical acceptance owner runs these commands as the logged-in test user on
the Mac mini, with Softmax fully quit (including before cleanup). Replace
`NEWER_TAG` with the actual verified successor tag from the release manifest:

```sh
# Preserve only the relevant preference; never restore an entire stale domain.
# Use a fresh directory and retain it until cleanup succeeds.
backup=$(mktemp -d "$HOME/softmax-feed-backup.XXXXXX")
if defaults read com.softmax.app SUFeedURL > "$backup/previous" 2>/dev/null; then
  touch "$backup/existed"
fi
defaults write com.softmax.app SUFeedURL -string \
  'https://github.com/softmax-universe/coglet/releases/download/NEWER_TAG/appcast.xml'
defaults read com.softmax.app SUFeedURL
```

Install/launch the prior Developer ID app normally (not `--ui-testing`), leave
automatic checks off, then choose **Check for Updates…** in the menu or Settings.
Record the installed old/new versions, app signatures, successful relaunch and
feed URL. This preference does not alter the app signature or the pinned Ed25519
key; an invalid signature must still fail. Archive/signature checks alone do not
establish that this installed update worked. If the newer feed is unavailable,
stop and repair its publication rather than redirecting RC users to stable.

After fully quitting the updated app, restore exactly the prior feed state in the
same shell (or recover `backup` from the directory recorded above):

```sh
if test -f "$backup/existed"; then
  defaults write com.softmax.app SUFeedURL -string "$(cat "$backup/previous")"
  defaults read com.softmax.app SUFeedURL
else
  defaults delete com.softmax.app SUFeedURL
  # Expected: the domain/default pair does not exist, exit nonzero.
  if defaults read com.softmax.app SUFeedURL; then
    printf '%s\n' 'ERROR: test feed preference still exists' >&2
    false
  fi
fi
# Keep backup until the readback above matches its original state.
```

Relaunch normally. With no prior override it returns to the bundled stable feed
(which remains intentionally unavailable before the first stable release).
Do not delete unrelated Sparkle or application preferences. This procedure is
opt-in for the acceptance user only and does not enroll any other installed app.

Keep the feed release as a prerelease so it does not become GitHub's "latest"
product release. Releases share one global publication concurrency group; do not
publish older stable semantic versions after a newer one. To roll back, publish a **higher bundle build**
containing the known-good source; Sparkle rejects downgrades. Never replace the
public update key in installed apps without Sparkle's supported key migration.
