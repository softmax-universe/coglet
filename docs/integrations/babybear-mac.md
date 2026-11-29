# Baby Bear macOS embedded-runtime distribution

Owner: `t_01a224ab66974e3f` (BB Coglet M2-A). This is the producer boundary and
evidence statement for the macOS runtime archive, not a product rollout. The Baby
Bear Mac client host (M2-D) is a separate card and is not wired here.

## Producer boundary

`bash scripts/build-runtime-xcframework.sh` is unchanged. It builds the universal
(arm64 + x86_64) `libCogletRuntime.a` with WAMR interpreter-only and
`--features native-engine`, generates the C ABI header with cbindgen
(`coglet_runtime_configure/start/stop`, `coglet_surface_open/send/recv/close`),
packages one macOS slice as `CogletRuntime.xcframework` and link-smokes each
architecture against the SDK. `COGLET_XCFRAMEWORK_OUTPUT` chooses the output;
`COGLET_RUNTIME_TEST_HOOKS` stays unset (the workflow pins it to `0`) so
fault-injection exports are never compiled in. The release workflow also sets
`MACOSX_DEPLOYMENT_TARGET=14.0` for the build environment.

This is **archive/link evidence, not execution**. Only the arm64 link smoke is run
(on an arm64 runner); the x86_64 slice is link-only. Nothing here executes a guest,
a surface or the Baby Bear client.

## Immutable distribution

`.github/workflows/macos-runtime-release.yml` uses dedicated `macos-runtime-v*`
tags, never product `v*` tags. PR/manual runs build and seal the archive without
publishing. After exact-head review, green CI and queue landing, create a **new**
tag such as `macos-runtime-v0.0.0-rc1` on the landed main SHA. Never move a tag or
reuse a published release. The tag run publishes three assets:
`CogletRuntime-<tag>.macos.xcframework.zip`, `macos-runtime.json` and `SHA256SUMS`.
Publication checks that the tag names the build SHA and that SHA is an ancestor of
main, uploads a draft, downloads it, compares manifest and checksums with the
originals and verifies every ZIP member before making the prerelease visible. A
failed draft is kept for diagnosis, not replaced.

`release/macos_framework.py seal|verify` records the exact checkout SHA, rustc and
Xcode versions, platforms, minimum macOS, per-file hashes and the ZIP digest/size.
It refuses symlinks, wrong platform/architecture slices, malformed tags and archives
containing the `coglet_runtime_test_panic` or `coglet_surface_test_*` exports. Its
tests use synthetic archives and are not compiler evidence. The workflow additionally
extracts the sealed ZIP and re-links a probe against it for both architectures.

The Baby Bear pin records tag, source SHA, manifest SHA256 and ZIP SHA256/size. The
manifest digest is not a signature: trust comes from the reviewed release workflow
and the product's independently pinned ZIP digest. Consumers fail closed on any
mismatch and never fall back to unversioned Actions artifacts.
