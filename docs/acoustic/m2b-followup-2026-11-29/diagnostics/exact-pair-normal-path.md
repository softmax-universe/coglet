# Exact-pair hardware result and normal-path candidate (2026-12-02)

No acoustic or merge clearance. Both complete failed seed-203 attempts and all
frozen detector/threshold/timeline inputs are unchanged.

## Signed diagnostic result

David signed source `2cb0ee9203ffdcd84493c1599ddc9d2011e43d94` using the
original identity. Strict original-leaf/identifier verification passed. All 37
file-backed Mach-O sections match raw release SHA256
`411633b0b60b22ac7e1264c086637cece8d3af4dec505db1c4e6d57d194807f9`.
Fresh app read-only microphone preflight returned status 3.

Only the authorized TWO soundless reused-host cycles were run. Reproduce the
retained 18-file manifest and counts with `python3 diagnostics/exact-pair-summary.py`
from this directory. Exact-PID observer: 38 samples, 32 active-output samples,
ALL physical USB input 94 / LG output 79. Fresh UID inventory retained. Both AU
units retained private aggregate 148 in cycle 0 and 158 in cycle 1 through start.
Measured capture counts were 40,800 and 38,400; no starved cycle or setter recovery.
Frame/drain telemetry is host-observed, not callback/hardware timing.

After exit device inventory and all three defaults were unchanged; volume was
35 before and after, and no face-acoustic process remained. No calibration,
playback, volume write, default write, consent request, installed app or shared
service change occurred. Post-exit inventory alone does NOT prove explicit
per-cycle destruction: process exit itself can remove private aggregates. The
candidate adds per-graph destroy receipts; next observer must sample inventory
between cycles as well as after exit.

## Normal-path implementation candidate

Source `0e5ab531229fc50c5e69f7da0b0f46b6c97e2fee` makes the owned exact pair the
normal AEC-OFF/default-input/explicit-output path, without requiring the old
experiment environment flag. It still REQUIRES distinct input-only and output-only
endpoints. Invalid/mixed-direction pairs throw before creation, never fall back.
The existing private aggregate composition, drift policy, binding, full+active UID
validation and engine-before-aggregate cleanup are retained. The old explicit
experiment flag retains its restrictions; it cannot enable unsupported AEC modes.
The internal class name `DiagnosticDuplexRoute` is retained to keep the diff small.

This is a bounded route correction, NOT a generalized AEC implementation. Default
AEC/no-explicit-UID operation keeps its old path. Other explicit-UID modes keep
the old selectors but now require AU CurrentDevice retention before prepare and
after start, failing closed on mismatch/error/short read. An unvalidated aggregate
is rejected even if it might include the desired device. This can conservatively
reject physically correct explicit routes; no physical/AEC parity is claimed.
No system default is mutated to make a check pass.

A default input is resolved anew at each graph start and snapshotted into the
owned aggregate. It does not automatically follow later default-input changes.
Existing graph configuration-change rebuilds re-resolve at start; default-change
notifications and unplug behavior on this aggregate remain unqualified. The public
configuration/protocol/schema has not changed.

Named injected checks cover the normal path without the flag, default/AEC/explicit
input paths doing no aggregate I/O, invalid pair rejection before creation, and
lazy/exact fail-closed retention reads, in addition to the original eight ownership,
membership and restriction tests. These tests are not hardware proof. Actual full
native test/build receipts live on the mini as `production-route-{tests,build}-rune1c0eda3`;
results were read back: full tests rc0 (96 FaceMac XCTest, 2 CaptureProgress
XCTest, 43 Swift Testing), including the new pump regression and both previously
failing worker cases. Release build rc0, complete in 282.42 seconds. Zero-test
sections are not counted. Raw release SHA256:
`411cad5ac80756de88d4b581644db8f56d56e1d2c4693f4539b0b3f34c1caf0c`.
Full raw native logs and hash manifest are retained in `rune1c0eda3-native/`.

The new binary needs a NEW source/hash-pinned owner-terminal original-identity
signature. Do not overwrite or re-sign any existing good bundle. After signing,
repeat strict identity, section correspondence and read-only permission checks.
Run only two bounded soundless cycles on the NORMAL path (no experimental env
flag), with per-launch route tracing, independent exact-PID physical observer,
between-cycle aggregate inventory, destroy receipts, and unchanged defaults/volume.
No acoustic runner/volume changes for this step.

The new staged recipe is `W/sign-production-route-0e5ab531.sh`, SHA256
`306d954e17bd5fff7888ac0cdd3fa2bb00e2ed241dc23400b07d736df15418a6`.
Readback and `bash -n` pass. It pins clean native source `0e5ab531`, the actual
full-test/release rc0 files and raw hash above, and signs only into NEW
`W/production-route-signed-0e5ab531/FaceAcoustic.app`. It has NOT been invoked by
the worker. Do not change the mini checkout or rebuild while this recipe is pending.
The owner command in native Terminal is:

    ssh -t daveey@daveey-mini-1 'bash /Users/daveey/.hermes/kanban/workspaces/t_01a21f98abd81602/sign-production-route-0e5ab531.sh'

Enter the keychain password only at the native prompt, never in chat. After
`signed_ok`, unblock this card; unblocking alone does not perform signing.
This authorizes only two soundless normal-path cycles, no playback. Use
`normal-path-observer.py` (syntax/help checked, not yet hardware-executed) with
explicit workspace, NEW app and fresh output paths. It explicitly sets the old
experiment flag to 0 and samples device inventories between cycles. Preserve
partial errors and analyze them rather than calling `open` rc0 a pass.

Only after actual running-route and lifecycle verification may a separately bounded
non-confirmatory calibration/word/duck discriminator ground the remaining failures.
A soundless route success does not validate playback format, latency, coupling,
starvation after rare recoveries, or held-out word accuracy. No blind seed-203 retry.
One fresh guarded full seed 203 must actually PASS frozen CLI checks before exact-head
independent review, green CI, ready status and merge queue can clear this card.

## Native worker failure diagnosis and correction candidate

The exact-head Swift CI run `46806119277` failed the SAME five assertions as the
previous native full suite: bounded-mailbox expected 128 messages but got 28;
reply-promotion expected 128 but got 27, then drain watchdog and final-reply equality
failed. The 27 messages are an exact prefix in the expected order, not a reordered
reply. These are actual failures, not a declared flake.

`FaceRuntimeWorker.pump` allowed 16 iterations but broke whenever inbound was empty,
even after a successful outbound send. Thus no-input backlogs advanced only one
message per timer invocation. The candidate continues on either outbound or inbound
progress, preserving the bound, head pinning, close fences and receive burst. A
would-block send plus empty inbound yields immediately. This addresses concrete
throttling; only real execution can establish resolution of the watchdog failures.

`testOnePumpDrainsBoundedOutboundBurstWithoutInboundAndYieldsOnWouldBlock` disables
the timer through an internal seam and explicitly drives the same queue-confined
pump: one would-block attempt, identical-byte retry, exactly 16 accepted sends,
then the remaining four. Existing order/count/watchdog assertions are NOT relaxed.
This scheduling correction changes no wire format or runtime protocol.
