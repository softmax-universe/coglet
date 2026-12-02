# Normal-path two-cycle attempt (2026-12-02, run 4ef6253b)

Status: **INCOMPLETE physical-route verification, NOT acoustic or merge clearance.**
Exactly the owner's two authorized SOUNDLESS cycles were executed; no additional
cycles, calibration or playback were launched. No signing is needed again for
this same binary. Both complete FAILED seed-203 attempts remain preserved and all
frozen thresholds/detectors/timelines are unchanged.

## Signature and hardware receipts

David's production-route `0e5ab531` bundle passes strict original leaf
`06D35E0DA123469AAF6A1A3F9B5EE39CFD1617AF` and identifier
`com.softmax.coglet.faceacoustic`. All 37 file-backed Mach-O sections match raw
release SHA256 `411cad5ac80756de88d4b581644db8f56d56e1d2c4693f4539b0b3f34c1caf0c`.
Fresh app-launched, read-only microphone preflight reports status 3.

Two normal-path reused-host cycles ran with route trace enabled and the old
experimental flag explicitly zero. Both captured 38,400 measured frames, with no
starvation or setter recovery. Native AU after-start readbacks retain private
aggregate 149 then 159. Each has a native `face-audio-owned-route-destroy` receipt
with status 0. These are native receipts, NOT independent physical-route proof.

The independent observer produced **zero process-route rows**. Its executable
`pgrep -f` pattern used the `.hermes` alias, while the signed app resolves under
`.bb-hermes`. This is a concrete path-matching defect, consistent with the empty
observation. There is no contemporaneous recorded `pgrep` result, so that causal
attribution is not an independently reconstructed PID trace. Do not substitute
native AU readbacks or the prior experimental binary's physical routes for the
missing current-binary data.

All 68 global device-inventory snapshots contain only physical devices 73,79,94,
including during active graphs. Private aggregates were never visible in this
observer's global list. Therefore their absence between cycles does NOT prove
explicit cleanup; only the native destroy receipts exist for that claim. The
post-exit inventory and all defaults match prelaunch, volume is 35 before/after,
and final `pgrep -x face-acoustic` found no remaining process. No volume/default,
consent/TCC/ACL, installed app, or shared service change was made. Room PCM was
not persisted.

Reproduce retained evidence hashes and counts:

    python3 docs/acoustic/m2b-followup-2026-11-29/diagnostics/normal-path-summary.py

It verifies all 19 file hashes and explicitly reports INCOMPLETE. The original
observer is retained beside the raw artifacts in `run4ef6253b/`. Raw evidence was
published first at `9c6b49db1375dce35416b7ada2cdefbda4a91f09` on
`evidence/m2b-normal-route-run4ef6253b`. The mini additionally retains an archive
`W/normal-path-run4ef6253b-evidence.tar.gz`, SHA256
`168ac5317110d093b7d161345014ba201dfd6bfab1cc6bf2ec541d9ea76d1dc4`.

## Corrected observer and authorization boundary

The maintained helper now matches canonical executable paths using bounded `ps`
queries, with the same exact-path prelaunch absence check. Observation/termination
additionally require this fresh run's unique `--out` suffix. It fails closed on
missing active samples or wrong physical endpoints. Its cleanup runs on sampling
errors as well as timeouts, distinguishes TERM sent from observed disappearance,
reaps its own `open` waiter, and attempts after-state receipts even after failure.
It never treats private-device invisibility as cleanup proof.

An independent helper review requested these cleanup/identity corrections before
any future hardware execution; they have been implemented with pure regression
coverage. All 11 observer tests actually passed on Linux and on the mini's Python
3.9. A harmless aliased `/bin/sh` process (no app or audio) additionally proved
canonical PID selection plus unique-argument ownership and verified TERM exit on
macOS. Raw Mac test and PID receipts are in `run4ef6253b/observer-pure-mac/`;
source is pinned to `1479c07e0a0e6df71c1a433480f9554d80e98493`. The 32 existing
acoustic Python tests also pass. That review is not final exact-head PR approval.
No additional hardware run has qualified the corrected helper yet.

The previous authorization was explicitly limited to TWO cycles and is consumed.
Next owner decision: authorize **one additional two-cycle SOUNDLESS normal-path
attempt with the same already-signed bundle and corrected observer**, or keep the
card paused. This needs no signing or password, no playback/volume/default write,
and grants no full proof/merge clearance. Do not perform a blind seed-203 rerun.
After actual physical LG+USB evidence, a separately bounded non-confirmatory
calibration/word/duck discriminator is still needed before a guarded full 203.

## Current-head CI diagnosis (not clearance)

PR228 head `ab1c5db7be9903cb08708d7c0e0202b03ed7be7a` is OPEN+DRAFT/unmerged.
GitHub Swift and rust-core are failed, not green:

- Swift run `46934799984`, job `143653373103`: the production-runtime WAL replay
  step hits its 5-minute step timeout while Rust compilation is still underway;
  no WAL replay test result was reached. All preceding Swift build/unit/timeline
  steps passed. The existing workflow has a 5-minute budget for this step versus
  15 minutes for later native steps. This is not the previous worker assertion
  failure. Shared workflow changes require coordination under AGENTS.md; none
  was made or bypassed here.
- rust-core run `46934800054`, job `143653439034`: native_operational has 38 pass,
  1 failure, `native_dispatch_rechecks_clock_after_guest_outlives_grant`, at
  `tests/support/native_expiry.rs:42`, `initializer did not outlive lease`. This
  is a fixture lower-bound timing assertion before expiry/no-dispatch validation,
  not a demonstrated production expiry defect. The unchanged fixture relies on a
  fixed Wasm loop taking longer than a 250,000us lease. A separate local targeted
  run passed in 0.37s, which does not clear the failed required CI. No test was
  skipped/quarantined, runtime assertion weakened, or CI rerun presented as green.

Both CI failures still require grounded resolution and real required-job success.
Frozen complete seed-203 PASS, final independent exact-head review, green CI,
ready status, merge queue and terminal MERGED verification remain mandatory.
