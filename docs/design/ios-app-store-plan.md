# iOS App Store Readiness Plan

- Status: Active engineering plan (Phase 0 landed; Phases 1–4 staged)
- Date: 2026-11-30
- Scope: Running Coglet/WASM inside App Store-distributed iOS applications (packaging, signing, Apple policy compliance, lifecycle, and verification)
- Related:
  - [ADR-0008: WAMR platform findings (ARMv7 and iOS)](../adr/0008-engine-findings-platforms.md)
  - [ADR-0022: Embedded product catalogs and recorded pod command admission](../adr/0022-embedded-product-catalogs.md)
  - [ADR-0031: Manage port, and patches on a plain filesystem](../adr/0031-manage-port-and-filesystem-patches.md)
  - [ADR-0037: Baby Bear iOS command disposition](../adr/0037-babybear-ios-command-disposition.md)
  - [ADR-0039: Fail-closed iOS process-scoped runtime clock](../adr/0039-ios-process-runtime-clock.md)
  - [Baby Bear iOS embedded-runtime rollout](../integrations/babybear-ios.md)
  - [Coglets and runtime](../cogent-design/coglets-and-runtime.md)

## Executive summary

Coglet's core execution model splits cleanly into two halves on iOS:

1. **Running sandboxed, bundled WASM inside an iOS app works.** Coglet already compiles WAMR in pure interpreter-only mode ([CMakeLists.txt](../../crates/coglet-engine-wamr/native/CMakeLists.txt)), disables JIT/AOT and hardware signal bounds checks, patches Darwin `mmap` to avoid `MAP_JIT` on non-executable linear memory ([build.rs](../../crates/coglet-engine-wamr/build.rs)), builds an arm64 device + simulator XCFramework ([build-ios-runtime-xcframework.sh](../../scripts/build-ios-runtime-xcframework.sh)), and uses a sandbox-safe process-scoped clock ([ADR-0039](../adr/0039-ios-process-runtime-clock.md)).
2. **Pushing new or self-modified `step.wasm` binaries over the air to an App Store app does not.** While an interpreter can technically execute `.wasm` bytes written to app storage, downloading executable bytecode that introduces or alters app functionality violates **App Store Review Guideline 2.5.2** and falls outside **DPLA §3.3.1(B)** (whose interpreted-code exception is scoped to WebKit / JavaScriptCore).

Therefore, App Store iOS apps will run **pinned, bundle-shipped `.wasm` modules** locally for low-latency/offline admission and reflexes, accept **data-only updates** (prompts, declarative skills, config) over the wire, and keep **dynamically patched/Factory-built `step.wasm` coglets on a remote router** with the iOS app acting as a thin native adapter.

## Feasibility and Apple policy boundaries

### Execution and sandboxing

- **Interpreter-only WASM is viable on stock iOS.** iOS enforces strict `W^X` and kernel code-signature verification (AMFI) on all executable memory pages. Standard third-party apps cannot obtain JIT entitlements. Pure interpreters treat `.wasm` bytecode as heap data, allocate no executable pages, and require **zero JIT or unsigned-executable-memory entitlements** (verified on macOS Hardened Runtime in [darwin_hardened.rs](../../crates/coglet-engine-wamr/tests/darwin_hardened.rs)).
- **No subprocesses or on-device toolchain.** iOS sandboxes block `fork`/`exec`/`posix_spawn`. The runtime must run in-process via the C FFI ([ffi.rs](../../crates/coglet-runtime/src/ffi.rs)) rather than as a `cogletd` sidecar, and WASM compilation remains off-device.

### Code signing and packaging realities

- **`.wasm` modules do not need Apple code signatures.** Because WAMR interprets them as data, AMFI only validates the host app's Mach-O binary (which statically links `libCogletRuntime.a`).
- **Required Reason APIs and `PrivacyInfo.xcprivacy` (`ITMS-91053`).** `libCogletRuntime.a` transitively invokes Apple Required Reason APIs: `mach_absolute_time` (via Rust `std::time::Instant::now()`) and `stat`/`fstat` (via `std::fs` and `rusqlite`). Because static `.a` archives cannot embed resources, App Store Connect requires a privacy manifest declaring `NSPrivacyAccessedAPICategorySystemBootTime` (`35F9.1`) and `NSPrivacyAccessedAPICategoryFileTimestamp` (`C617.1`).
- **Distribution signing.** Unlike [Softmax Mac](../releasing-softmax-mac.md) (Developer ID + `notarytool` + Sparkle), iOS apps require an Apple Distribution certificate and App Store / TestFlight / Ad Hoc provisioning profile. First-party static linking signs `libCogletRuntime.a` into the host `.app`; distributing `CogletRuntime.xcframework` to external apps requires signing the `.xcframework` bundle itself.

### App Store Review policy matrix

| Execution pattern | App Store status | Policy basis |
| --- | --- | --- |
| Bundled `.wasm` inside `.ipa` (reviewed per app release) | Allowed | Self-contained bundle; pure interpreter; no dynamic feature injection (matches [ADR-0022](../adr/0022-embedded-product-catalogs.md) / [ADR-0037](../adr/0037-babybear-ios-command-disposition.md)). |
| OTA data-only patches (prompts, declarative skills, `/data` config) with pinned bundled `step.wasm` | Allowed | Data updates do not download executable code. |
| Remote router-hosted mutable coglets + thin native iOS adapter | Allowed | Dynamic WASM executes off-device; the iOS app exposes only a fixed, reviewed native adapter surface. |
| OTA pushed `step.wasm` via `manage.patch` / Factory into WAMR on iOS | High risk / reject | Violates Guideline 2.5.2; custom non-WebKit interpreters are outside DPLA §3.3.1(B); Guideline 4.7.2 restricts exposing native APIs to downloaded code. |

## Phase 0: Completed now

The following low-risk, non-breaking hardening changes land with this plan:

1. **Strip `MAP_JIT` and forbid `MMAP_PROT_EXEC` on iOS** in [crates/coglet-engine-wamr/build.rs](../../crates/coglet-engine-wamr/build.rs). On `aarch64-apple-ios` and `aarch64-apple-ios-sim`, `posix_memmap.c` is patched to fail closed in both `os_mmap` (`return NULL`) and `os_mprotect` (`return -1`) if `MMAP_PROT_EXEC` is ever requested, and never references `MAP_JIT`.
2. **Gate `tokio` behind the `device` feature** in [crates/coglet-runtime/Cargo.toml](../../crates/coglet-runtime/Cargo.toml) and enforce its exclusion from embedded iOS/macOS dependency graphs in [check-embedded-dependencies.py](../../crates/coglet-runtime/tools/check-embedded-dependencies.py). This shrinks `libCogletRuntime.a` and eliminates unused async thread-pool code from embedded iOS builds without changing `Cargo.lock`.
3. **Commit the canonical iOS Privacy Manifest** at [crates/coglet-runtime/ios/PrivacyInfo.xcprivacy](../../crates/coglet-runtime/ios/PrivacyInfo.xcprivacy), declaring `NSPrivacyTracking = false` and the exact Required Reason API codes (`35F9.1` and `C617.1`), validated by automated tests in `scripts/tests/test_ios_runtime.py`.

## Phased roadmap (follow-up work)

### Phase 1: Packaging, symbol hygiene, and XCFramework distribution

- **Static `.framework` XCFramework layout + embedded privacy manifest:**
  Update [build-ios-runtime-xcframework.sh](../../scripts/build-ios-runtime-xcframework.sh), [ios_framework.py](../../release/ios_framework.py), and [.github/workflows/apple-runtime-release.yml](../../.github/workflows/apple-runtime-release.yml) to package each slice as a static `CogletRuntime.framework` (Mach-O static archive, `Headers/`, `Modules/module.modulemap`, `Info.plist`, and `PrivacyInfo.xcprivacy`) instead of bare `-library libCogletRuntime.a -headers`. This lets Xcode and SwiftPM automatically merge the privacy manifest and prevents `ITMS-91053` without requiring host apps to copy the plist manually. Coordinated as a new `ios-runtime-v*` release so Baby Bear can bump its pin cleanly.
- **Prevent bundled SQLite symbol collisions:**
  `native-engine` currently pulls in `coglet-db` → `rusqlite` with `bundled` ([crates/coglet-db/Cargo.toml](../../crates/coglet-db/Cargo.toml)), exporting unprefixed `sqlite3_*` symbols into `libCogletRuntime.a`. Split `coglet-db` behind a separate optional feature (off when an iOS app does not use ABI 0.2 DB imports) and/or localize/hide `sqlite3_*` symbols in the static archive so host apps linking `libsqlite3.tbd`, GRDB, or SQLite.swift cannot hit duplicate-symbol linker errors.
- **Sign distributed XCFrameworks:**
  Add optional codesigning in [.github/workflows/apple-runtime-release.yml](../../.github/workflows/apple-runtime-release.yml) (`codesign --timestamp -v --sign`) when publishing `CogletRuntime.xcframework` for external consumption.

### Phase 2: App Store immutable-code policy and data-only patches

- **Enforce immutable `.wasm` on iOS:**
  Add a fail-closed policy mode (default on `target_os = "ios"`, opt-in elsewhere via feature/config) in [code_update.rs](../../crates/coglet-runtime/src/code_update.rs) and `coglet_runtime_start` ([ffi.rs](../../crates/coglet-runtime/src/ffi.rs)) that refuses any runtime mutation of `/code/bin/step.wasm` and verifies bundled `.wasm` bytes against a build-pinned SHA-256 digest.
- **Data-only `manage.patch` profile:**
  When [ADR-0031](../adr/0031-manage-port-and-filesystem-patches.md) `manage.patch` lands on the wire, support a `data-only` patch profile on iOS that permits signed updates to prompts, declarative skills, and `/data` configs while rejecting executable `.wasm` replacements.
- **Router-offload mode for mutable coglets:**
  Keep Factory-edited and hot-patched `step.wasm` coglets on the remote router, connecting the iOS app over Swift's `Network.framework` / `URLSession` (handling Wi-Fi↔cellular handoff, NAT64, VPNs, and background suspension cleanly) rather than qualifying `iroh` DNS inside iOS background transitions.

### Phase 3: iOS runtime lifecycle and multi-instance FFI

- **WAL rollover across iOS process kills:**
  Under [ADR-0039](../adr/0039-ios-process-runtime-clock.md) ([clock.rs](../../crates/coglet-runtime/src/execution/clock.rs)), iOS uses a per-process CSPRNG epoch so reopening an anchored WAL after OS termination/jetsam refuses startup by design. Add a first-class host-side WAL rotation API that retains prior WALs read-only for receipt reconciliation/audit and starts a fresh unanchored WAL carrying durable `/data` state forward without renewing expired leases or grants.
- **Replace process-global FFI statics with explicit handles:**
  Refactor [ffi.rs](../../crates/coglet-runtime/src/ffi.rs) (and WAMR owner slots in [bridge.c](../../crates/coglet-engine-wamr/native/bridge.c)) from single process-global `BINDING`/`RUNTIME` statics to opaque `*mut CogletRuntime` handles so iOS apps can run multiple coglets or concurrent live + shadow sessions without global lock contention.
- **iOS memory pressure and Data Protection integration:**
  Document and enforce tight `runtime_bytes` / linear-page budgets (especially for iOS App Extensions with 15–50 MiB jetsam limits), store WALs under `NSFileProtectionCompleteUntilFirstUserAuthentication` where appropriate, and fence admission immediately on `protectedDataWillBecomeUnavailable` and `sceneDidEnterBackground`.

### Phase 4: Simulator, physical-device, and App Store Connect qualification

Current CI proves arm64 archive compilation and iPhoneOS SDK linking only. Before shipping an App Store release:

1. **iOS Simulator execution gate:** Run end-to-end guest execution, compute exhaustion, watchdog interruption, and WAL rollover tests inside an actual iOS Simulator host target.
2. **Physical iPhone lifecycle gate:** Verify foreground/background suspension, jetsam/relaunch WAL rotation, locked-device protected-data fencing, and one-tap rollback on a signed physical device.
3. **App Store Connect static validation gate:** Run `xcodebuild archive` followed by Xcode Organizer **Validate App** (or `xcrun altool --validate-app`) on a host app linking `CogletRuntime.xcframework` to confirm zero `ITMS-90338` (non-public API), `ITMS-91053` (privacy manifest), and `ITMS-90087` (architecture/slice) errors prior to App Review submission.
