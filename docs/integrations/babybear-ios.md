# Baby Bear iOS embedded-runtime rollout

Owner: `t_01a2084e0e33453d`. This is the integration plan and evidence boundary,
not a completed product rollout. For broader App Store policy, signing, privacy
manifest, and lifecycle readiness across iOS apps, see the
[iOS App Store readiness plan](../design/ios-app-store-plan.md).

## Producer boundary

`bash scripts/build-ios-runtime-xcframework.sh` builds two distinct static-library
slices: `aarch64-apple-ios` with iPhoneOS, and `aarch64-apple-ios-sim` with
iPhoneSimulator. Both are arm64 and target iOS 15.0. Intel iOS simulators are
not supported. The existing universal macOS builder is unchanged. WAMR remains
interpreter-only; no AOT/JIT policy changes or protocol extensions are involved.

The builder runs cbindgen, compiles the real native-engine runtime, verifies each
architecture, refuses fault-injection symbols, links the exported C ABI against
both SDKs and verifies each linked platform with vtool. It then packages both
libraries as `CogletRuntime.xcframework`. `COGLET_IOS_XCFRAMEWORK_OUTPUT` chooses
an output directory; an existing framework is refused rather than overwritten.
`--plan` prints the finite build matrix without requiring Xcode or writing files.

The `ios-runtime` job in WAMR platforms builds this archive on a GitHub macOS
runner and retains the framework, symbol inventory and link diagnostics. That
job is **archive/link evidence**, not simulator or device execution. The Python source/admission tests are not compiler evidence. CI execution must be
recorded before accepting a target; Linux engine tests cannot establish it.

The current immutable `v0.0.0-rc1` Release has no xcframework and predates Apple
qualification PR62. Do not change its tag or upload a replacement under it. Before
Baby Bear consumes a framework, publish a new immutable release containing these
slices and pin release URL, source SHA and asset SHA256 in the product. An Actions
artifact is useful build evidence, not a substitute for that product pin.

## Resident multi-guest embedding

Required invariant: voice and avatar remain distinct coglets, each with its own
manifest, compiled guest, native schedule and exclusively owned WAL. Co-residency
does not merge identities, grants, private event queues, catalogs or guest state.
Distinct instances keep their own loaded guest and may step in parallel on
different threads. Calls on one instance are still serialized by its owner.

Use the additive opaque `coglet_runtime_instance` API instead of the legacy
process-global configure/start functions:

1. Call `coglet_runtime_instance_create(binding, n, &instance)` separately for
   each immutable trusted binding (`surface`, `permitted_coglets`). It creates a
   stopped instance and clears the output pointer on failure.
2. Call `coglet_runtime_instance_start(instance, config, n)` with the existing
   trusted start JSON: absolute `wal`, `setup`, optional `native_schedule` and
   exact-byte-pinned trusted extension catalog(s). Use a different WAL per guest.
   A second owner of the same WAL is still refused by the existing lock.
3. Call `coglet_surface_open_instance(instance, 1, &link)`. Existing
   `coglet_surface_send`, `recv` and `close` route through that link's retained
   owner. Negotiate and grant each link independently; an instance handle is
   trusted host custody, not guest authority or a cross-coglet router.
4. Serialize calls on an instance and all its links. Distinct instances may be
   serviced independently, but the host still owns polling and I/O arbitration.
   Do not assign exclusive physical resources twice merely because two services
   can coexist. This is not a second microphone/speaker owner.
5. Close every owned link before `coglet_runtime_instance_stop` or `destroy`.
   Both return 1 while any link exists (including negotiation-only links).
   Stop retains the immutable binding for restart; destroy frees it and a 0
   result invalidates the handle forever. Null destroy is a successful no-op.

Create/start/open return 0 on success, -1 on invalid input (or already started),
-2 on caught panic/startup failure. Status returns 0 running, 1 stopped, -1 null,
-2 new guest failure or caught panic. A caught unwind fences only its owner,
including queued output; close its links, then stop to discard uncertain state
before restart. Stopping another instance or the legacy slot cannot clear that
fence. Aborts, signals, OOM and invalid pointers are not contained. Restart never
replays historical failed batches; durable unresolved-attempt rules still apply.
The legacy global API remains available unchanged for single-instance consumers.

Named acceptance mapping (`crates/coglet-runtime/tests/native/embedded_instances.rs`):

- `instance_null_errors_and_output_clearing`: actual exported pointer validation
  and negotiation-only link lifetime.
- `instance_service_lifecycle_wrong_binding_and_stop_isolation`: independent
  bindings/services, wrong-owner hello, duplicate WAL refusal and restart isolation.
- `instance_panic_fences_are_owner_scoped_and_other_stops_cannot_clear_them`:
  test-hook-only unwind recovery and cross-owner/legacy fence isolation.
- `two_native_guests_keep_independent_bindings_wals_schedules_and_restarts`:
  two distinct resident WAMR programs emit distinct actions and commit independent
  measured journals while either instance can restart without invalidating its peer.

Run `cargo test --locked -p coglet-runtime --no-default-features --features
native-engine,ffi-test-hooks --test embedded_instances` for all four. Linux C-pointer
execution proves co-residency, not iPhone audio, sandbox or suspend qualification.
The iOS builder SDK-links every new production entry point on both slices and
refuses both legacy and instance fault-injection symbols. Publish the immutable
framework through the existing dedicated tag workflow after queue landing.

## Product integration and side-by-side contract

The Baby Bear implementation belongs in `softmax-universe/babybear`, alongside
`pods/ios/Sources/BBIOSPodRuntime` and the host app under `ios/`. Framework-neutral
build support stays in coglet. Keep the existing pod identity, hub ownership,
permissions, unknown-command receipts and background/foreground protections.
Never copy credentials or private production recordings into hosted tests.

1. Keep native pod behavior selected by default. Feed the same bounded, synthetic
   lifecycle/command trace to the native decision path and an embedded Wasm guest.
2. During shadow comparison, only the native path may actuate hardware, publish
   commands or return production receipts. The shadow produces comparison intents
   only; it must not open a second microphone, speaker or network command owner.
3. Compare canonical decision/action projections and final state for foreground,
   background, unlock, network loss/recovery, revoked permissions, duplicate IDs,
   unknown outcomes and guest failure. Retain exact source/guest/artifact hashes
   and the per-case results; a fixture-generated expected result is not an
   observed side-by-side comparison.
4. Permit selection only after the recorded comparison matches. One selected
   executor owns actions at any point. Rollback closes embedded links, stops the
   runtime and selects the preserved native lane without replaying historical
   unknown or already-dispatched commands. Guest failure fences new execution;
   it must not silently redeliver through the native path.
5. Exercise the actual Baby Bear app's unit/UI targets on its native simulator CI
   path, with positive named execution and no skipped requested cases. Include
   durable suspend/resume and rollback. This does not establish physical-phone
   sandbox, audio or background-runtime qualification.

## Immutable framework distribution

`.github/workflows/apple-runtime-release.yml` uses dedicated `ios-runtime-v*` tags,
not product `v*` tags. Main/manual runs build and seal the same archive without
publication. After independent exact-head review, green required/Apple CI, queue
landing and main verification, create a **new** tag such as
`ios-runtime-v0.0.0-rc1` on that landed source. Never move it or reuse a published
release. The tag run rebuilds both slices, then publishes three assets:
`CogletRuntime-<tag>.xcframework.zip`, `ios-runtime.json` and `SHA256SUMS`.
Publication checks main ancestry and the remote tag, downloads the draft, compares
its manifest/checksums to the originals and verifies every ZIP member before
making the prerelease visible. A failed draft is retained for diagnosis, not
silently replaced.

`release/ios_framework.py` records the exact checkout SHA, rustc/Xcode versions,
both platform entries, per-file hashes and ZIP digest/size. Its packaging tests
use explicitly synthetic archives and do not establish compilation. The existing
builder supplies architecture, symbol and SDK-link checks. This distribution is
still not simulator execution or physical-phone qualification.

The Baby Bear pin must record the immutable release URL, source SHA and ZIP
SHA256; verify all three before extracting to its dependency directory. The
manifest's own digest is not a signature: trust comes from the reviewed release
workflow and the product's independently pinned ZIP digest. The consumer must
fail closed on a mismatched pin, missing slice or checksum; do not fall back to
unversioned Actions artifacts. Existing `v0.0.0-rc1` stays untouched.

## Landing gates still open

- Actual iOS framework build/SDK link CI and independent exact-head review.
- New immutable framework release and verified Baby Bear pin.
- Embedded Baby Bear guest and native/shadow/selected ownership wiring.
- Recorded side-by-side parity and rollback in native iOS unit/UI execution.
- Required CI plus optional `apple`, `macos` and `swift` green on the reviewed
  head, normal merge gates and final same-card review. No EO1 pilot dependency.
