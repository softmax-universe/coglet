# Seed-203 confirmation status: FAILED, not merge clearance

## Latest normal-path attempt (2026-12-02, run 4ef6253b): observer INCOMPLETE

The new production-route `0e5ab531` bundle is now owner-signed and verified:
strict original identity, all 37 file-backed sections, fresh microphone status 3.
Exactly two authorized SOUNDLESS normal-path cycles completed with 38,400 frames
each, no starvation/recovery, AU aggregate 149/159 retained through start, and
native per-cycle destroy status 0. However, the independent observer recorded
ZERO process-route rows; its unresolved executable alias is a matching defect.
Physical normal-path routing remains UNVERIFIED. All 68 global inventory samples
omit private aggregates even while active, so their absence cannot prove cleanup.
Defaults/inventory and volume 35 unchanged; final no app process. No playback.

See `diagnostics/normal-path-attempt-run4ef6253b.md`, raw receipts under
`diagnostics/run4ef6253b/`, and executable `diagnostics/normal-path-summary.py`.
Corrected observer identity/cleanup/no-samples handling has 11/11 pure tests on
Linux AND the mini; a harmless aliased-shell check on the mini verified exact
PID selection and actual TERM disappearance. It launched NO additional acoustic
cycle. The two-cycle allowance is consumed; request an explicit owner decision
for one additional two-cycle soundless attempt with the SAME signed bundle, not
another signing/password flow. Prior seed-203 failures and frozen limits remain
unchanged; Swift timeout and rust-core initializer-timing CI failures also remain
open. No acoustic/merge clearance or final exact-head review is claimed.

## Prior signed exact-pair result and normal-path candidate (2026-12-02, run e1c0eda3)

The original-signer `2cb0ee92` bundle passed strict leaf+identifier and all 37
file-backed section checks; fresh app microphone status was 3. TWO soundless
exact-pair cycles now show actual physical USB 94 input / LG 79 output in ALL
32 active-output samples (38 samples total). Both retained their private aggregate
through start; measured frames 40,800 and 38,400, no starvation or setter recovery.
Post-exit inventory/defaults unchanged, volume 35 before/after. This is NOT
per-cycle destruction proof, playback/AEC qualification or seed-203 acceptance.
Reproduce retained evidence with `diagnostics/exact-pair-summary.py`.

`diagnostics/exact-pair-normal-path.md` describes the new bounded normal-path
candidate, native worker throttling diagnosis, named regressions and remaining
signing/hardware gates. The normal route correction is AEC-off, default-input,
explicit-output and distinct input-only/output-only endpoints ONLY. Other explicit
routes fail closed if their AU device is not retained; default/no-UID AEC behavior
is unchanged. Native full tests now pass (96 FaceMac XCTest, 2 CaptureProgress,
43 Swift Testing), and release build rc0. The NEW binary still needs a new owner
signature and normal-path hardware validation. All old FAILED proof
attempts and frozen limits remain unchanged. No merge clearance.

## Prior bounded route localization (2026-12-02, run 3cfe8ab9)

The new original-signer `3805e4a3` bundle was verified against all 37 raw
file-backed Mach-O sections and fresh app microphone status 3. Exactly two
soundless cycles isolate route reversion to inputNode materialization: selected
LG AU 79 becomes default aggregate 147 immediately at that step and remains so
through start. Independent exact-PID observation has 30/30 active-output samples
on physical Mac mini Speakers 73, input USB 94 (fresh UID inventory retained).
36 samples total; both cycles capture 38,400 measured frames, no starvation or
setter recovery. No playback/volume/default/consent/service change. Volume 35
before/after. Reproduce with `diagnostics/route-stage-summary.py`.

`diagnostics/input-node-exact-pair-experiment.md` defines the next soundless-only
opt-in experiment and its restrictions. New source creates an owned private
exact-pair aggregate only with `FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR=1`, default
input, explicit output, AEC off and the reused-host diagnostic mode. Both node
units are materialized before binding. Full and active sub-device UID membership,
AU retention and cleanup are checked; no system default fallback or mutation.
It is not hardware-verified or a production fix, and deliberately rejects AEC
and mixed-direction endpoint pairs. Native build/tests and a NEW owner-signed
bundle are prerequisites, not implied successes. Both complete frozen seed-203
failures remain unchanged; no full proof was rerun. Production routing/AEC parity,
the acoustic failures, final independent review and green CI remain outstanding.

The original-signer FaceAcoustic bundle built from
`718308300bf878e38694522a681ea65e7db6bf34` was reused without rebuilding or
re-signing. Strict codesign verification passed and fresh read-only microphone
preflight reported `microphone_status=3`. System Profiler showed the same LG
output and mono Unknown USB Audio Device default input; output remained explicitly
pinned to UID `1E6DE476-0000-0000-0A1D-0104B5502278`. Installed Softmax processes
were not stopped, replaced or otherwise changed.

## Attempts and results

`route-verified-confirmation-failed/` preserves the earlier `rv-confirm-v1`
complete attempt and its failed check. Unified-log investigation recorded an
unrelated SSH-launched osascript changing system volume from 90 to 45 at
20:22:22 PST, preceding the large measured speaker-level drop. Attribution of
that other SSH client was not established. This remains FAILED evidence.

`volume-guarded-confirmation-failed/` preserves the fresh `rv-confirm-v2` attempt.
It ran during daytime after a fresh HID idle check (more than five minutes),
with no quiet-mode state file, authorized microphone and no other FaceAcoustic
process. The wrapper used exactly the previous run arguments and signed bundle,
polled system output volume approximately once per second, and would abort/VOID
on an observed deviation after volume reached 90. It did not enforce volume by
repeatedly writing 90. The prior system output volume, 35, was restored and read
back after the session. There was one unarmed startup poll at 35 and 442 armed
measurement polls at 90 (443 polls total). Sub-poll transients and other unmeasured
path changes are not excluded.

The harness returned rc=0 and `complete`, with exactly 145 requested rows:
25 direct-flush diagnostics, 60 barge, 20 duck, 20 capture and 20 stimulus.
The frozen CLI checker returned rc=1, FAIL. Thresholds were not re-derived.

Passing checks:

- Every latency limit; barge stop p95 76.65 ms, max 125.16 ms (limits 130/145).
- Gap control: 45 comparisons; minimum separation 181.81 ms (minimum 60).
- Complete barge tone/heard/stop data; zero over-credit and missed stimuli.
- Conformance: barge 60/60, capture 20/20, duck 20/20.
- Immediate duck level ratio 0.183–0.220, continued render in all 20 duck rows.
- One output setter failure accepted with matching requested-device readback;
  the occurrence is retained, not hidden.

Failing checks:

- Word-exact rate 45/60 = 0.75, below frozen 0.80. All 15 nonexact rows are
  conservative undercredits at the approximately 1000 ms offset: one credited
  word versus two detector-full words. No over-credit is present.
- Late duck ratio: 17/20 above 0.70, max 0.784. Its denominator is calibration
  tone p10, unlike the immediate ratio's own pre-barge reference.
- Direct-flush diagnostic 1400 Hz index 3: empty envelope, no measured stop,
  SNR 0. The preceding 1000 Hz index-3 row, not this row, records the setter
  recovery. This evidence does not establish a causal link between them.

## Bounded diagnosis, not a new gate

An empty envelope differs from a quiet signal: the harness returns no envelope
when captured sample count is at most 120 frames (5 ms at 24 kHz). With sufficient
capture, even digital silence produces a nonempty zero-valued envelope. The
failed diagnostic should have collected approximately 1.6 seconds after
`beginRun()`. Missing/insufficient captured PCM is therefore demonstrated;
weak acoustic coupling alone does not explain this row. The retained row has no
exact capture-count or callback-progress telemetry, so it cannot identify where
frames were lost.

Native `isRunning` is a stored lifecycle flag; `captureFailed` covers conversion
and queue-write errors, not absent capture callbacks. Backend health checks
running/failure/generation, not capture progress. The soundless characterization
source in `diagnostics/` is intended to exercise this observability gap through
an injected engine; it is not an acceptance test or a fix. The attempted Swift
test did **not execute**: it waited for the shared Swift build lock held by a
Babybear CI process (PID 14979) for more than seven minutes. Only this card's
waiter was terminated (rc -15), and the temporary test installed into FaceMacTests
was removed. The blocking log and rc are retained in `diagnostics/`; no test pass
is claimed, and the lock owner was not disturbed. No production watchdog policy,
startup retry, route fallback or shared-service restart is authorized by this
finding alone.

A separate existing signed-bundle mode, `--diagnose-duplex-lifecycle`, did execute
without a build or speaker playback: 200 cycles using `--default-input-uid`
validated against the same USB microphone and the explicit LG output UID. Every
cycle stopped successfully and captured at least 4800 frames; the terminal row
is `diagnostic-complete`. Room PCM was discarded, not saved. Raw JSONL/stdout/
stderr are retained in `diagnostics/capture-lifecycle-run3a93326c.*`. Volume
remained 35. This mode constructs a fresh FaceAudioKit per cycle, whereas the
measured harness reuses its kit across trial graph restarts. It also enqueues
no audio. Therefore it does not reproduce the failed direct-flush lifecycle,
clear the missing-capture row, or constitute acoustic acceptance. A next native
discriminator should match the reused-kit path before adding another fresh-kit
loop.

Calibration/run mismatch is also measurable. The current 1400 Hz calibration
p10 is 0.02999 versus 0.06704/0.06589 in seeds 201/202. Current pre-barge normalized
reference median is 4.137 versus 1.866/1.936. Multiplying by the respective
thresholds gives a combined-envelope amplitude proxy approximately
0.0621 versus 0.0625/0.0638. This is consistent with depressed calibration
relative to later measurements, not uniformly weaker subsequent playback.
The combined envelope is not a retained isolated-frequency measurement.
Room response, input-path behavior, calibration transients and callback
scheduling remain possible causes, not established facts. No physical movement
of the rig has been demonstrated.

The word proxies also differ by definition: adapter credit requires the second
span end at 1100 ms; detector-full means at least 97% occupancy of the interior
630–1070 ms window. Current nonexact rows have reported playback 981–1024 ms,
acoustic-heard proxy 1012.264–1093.942 ms and occupancy 0.982–0.995. This does not
establish a playback-counter defect or prove the entire 500 ms second word was
heard. Do not change either definition to make held-out data pass.

Next: distinguish capture starvation using soundless instrumentation/tests;
then design a bounded diagnostic that records calibration-to-run capture progress
and per-frequency reference stability before another acoustic confirmation.
Preserve all failures. Do not repeat full held-out runs blindly or fit thresholds
to the new failures. A new binary would need original-identity signing through
the supported owner-terminal flow, never a password in chat.

### Follow-up discriminator (run `1f372157`, source `f3d6876a`)

A cross-attempt read found a second relevant pattern. Run
`python3 docs/acoustic/m2b-followup-2026-11-29/diagnostics/recovery-starvation-summary.py`
to reproduce these zero-based row indices:

| Attempt | Setter recovery | Next row with missing capture |
| --- | --- | --- |
| rv-confirm-v1 | 26 (barge index 1) | 27 (barge index 2), exactly 0 capture samples |
| rv-confirm-v2 | 15 (1000 Hz index 3) | 16 (1400 Hz index 3), empty envelope |

These are the only recovery-tagged and empty-capture rows in the two retained
145-row attempts. The v1 zero-capture row predates the volume interference and is
a separate failure. Both missing-capture observations follow a recovery, but two
pairs do not establish causality or a HAL teardown mechanism. Ringdown does not
retain an exact frame count, so its empty envelope is not labeled exactly zero.

New diagnostic source adds `--diagnose-reused-host-lifecycle` alongside the old
fresh-kit mode. It reuses the actual Harness kit/TapDuplex, builds/closes a fresh
FaceSurfaceHost for each cycle and uses its actual 1 ms pump, 600 ms pre-roll,
300 ms lead-in and 1.6 s measurement window. It never calibrates, enqueues PCM,
requests microphone permission, changes volume or scores a conformance timeline.
The same explicit/default-input UID validation, existing authorization requirement,
1...200 cycle bound and fresh output-directory refusal apply. Missing capture
(<=120 retained frames) is recorded without a retry; three consecutive starved
cycles stop the diagnostic. Other host errors abort with cleanup. Summary fields
separate starvation after recovery from other cycles. No room PCM is persisted.

The new `capture-progress.jsonl` sidecar records frame/drain counts, first/last
drain times, maximum observed drain gap and lifecycle flags, including calibration
phases and ringdown. These are HOST-POLL observations, not callback timestamps,
physical capture timestamps or a callback-starvation root cause. It does not
isolate each calibration frequency's level, and does not resolve the calibration
mismatch or the word-exact discrepancy. Detector formulas, frozen thresholds,
fixture inputs and production audio start/stop behavior are unchanged.

Independent exact-source review of `f3d6876a` found no blocking source issue;
compilation and real hardware execution were explicitly outside that review.
The existing 32 Python acoustic tests passed in this run and the unchanged frozen
checker reproduced all four failure messages. Two new native CaptureProgressTests
cover fake-engine starvation across reused-kit starts and drain-summary/reset
behavior, not hardware capture. Native test/build execution is queued through the
normal host-wide Swift lock, not claimed passed. At 10:46 PST it was still held by
Babybear CI PID 14979 (since 09:58:29); that owner was not disturbed.

Queued mini job PID 86591 uses `W/drain-diag-run1f372157.sh` at source `f3d6876a`,
where W is `/Users/daveey/.hermes/kanban/workspaces/t_01a21f98abd81602`.
Read `drain-diag-{tests,build}-run1f372157.{log,rc}` before proceeding. It runs
`swift test --filter CaptureProgressTests` then
`swift build -c release --product face-acoustic`, both through the normal shim,
with a 3600 s lock-wait cap per command. No new bundle has been signed or launched.
Do not mutate its checkout while the job runs. After successful tests/build,
prepare a hash-pinned fresh original-signer bundle via the owner-terminal flow;
only then run the bounded soundless discriminator. Keep seed203 FAILED and PR228
draft until the original proof, final exact-head review and CI really pass.

## Actual output-route discriminator (run `89f04e07`, 2026-12-01 15:26–15:27 PST)

**Routing clearance is withdrawn.** A successful pre-start device setter, or a
setter-error readback matching LG device 79, does not establish the running graph's
physical output. New soundless observations demonstrate output-device reversion
in both the new reused-host diagnostic and the older fresh-kit diagnostic.

Run `python3 docs/acoustic/m2b-followup-2026-11-29/diagnostics/route-observer-summary.py`
to verify the 39-file evidence manifest and reproduce counts. Evidence is under
`diagnostics/run89f04e07/`; none of it is a held-out PASS.

The newly owner-signed `f3d6876a` bundle passes the strict original leaf + bundle
identifier requirement, and a fresh app-launched read-only preflight reports
`microphone_status=3`. Its 37 file-backed Mach-O sections exactly match the pinned
raw release build (`f3751312…15abb`); signing changes the whole-file hash. The
receipt is `reused-host-run89f04e07-binary-correspondence.json`. Native tests/build
from the preceding run actually completed: two `CaptureProgressTests`, zero
failures, then a successful release build. These are not acoustic acceptance.

The intended 200-cycle reused-host soundless diagnostic completed all 200 unique
indices, minimum 38400 retained frames, zero starved cycles and zero setter
recoveries; maximum host-observed drain gap was 129.169 ms. With no recovery
observed, it cannot test the recovery-followed-by-starvation association. It
neither played sound nor wrote volume nor persisted room PCM.

One pre-specified limited stability attempt (seed 1204, NOT seed 203) then
completed exactly 5 ringdown + 4 barge + 2 duck rows. Its guard recorded one
unarmed volume-35 poll, 43 armed volume-90 polls and restoration to 35; no audio
process remains. Calibration 1400-Hz p10 was **0.12287**, versus **0.02999** in the
previous guarded failed confirmation and **0.06704/0.06589** in measurement/rerun.
Late duck ratios were 0.284/0.333, but barge index 2 at offset 1510 ms credited two
words while the detector counted one (word-1 fraction 0.968, below frozen 0.97).
This attempt is diagnostic, not a passing pilot or confirmation. It demonstrates
continuing sensitivity/variability, not a physical calibration cause or fix.

### Running output differs from the requested LG UID

Read-only CoreAudio inventory maps device 79 to LG ULTRAWIDE (requested UID
`1E6DE476-0000-0000-0A1D-0104B5502278`), device 73 to Mac mini Speakers
(`BuiltInSpeakerDevice`), and current input 94 to the same validated USB-mic UID.
Default/system output is 73. LG exposes no readable master/channel scalar volume
in this inventory (`AudioObjectGetPropertyData` returns 2003332927); Mac mini
output scalar is 0.35 and mic input scalar is 0.75. System-volume polling is
therefore observation of the **default Mac mini output**, not an LG-volume receipt.
This inventory does not retroactively map every past input ID or measure LG's
physical volume setting.

A new external observer uses the SDK-documented
`kAudioHardwarePropertyProcessObjectList` (`prs#`), process PID (`ppid`),
`kAudioProcessPropertyDevices` (`pdv#`, input/output scopes), and running-input /
running-output flags (`piri`/`piro`). It logs only the exact harness process.
Two soundless cycles each were run without touching defaults, volume, TCC or
services:

- New signed reused-host mode: 36 observer samples, **30 active-output samples**;
  all active output device lists are **[73]**, input **[94]**, not LG [79].
- Older signed `71830830` fresh-kit mode: 12 samples, **6 active-output samples**;
  the same active output **[73]** and input **[94]**. This is not introduced by the
  new reused-host mode.

The native unified-log excerpt corroborates the observer, rather than merely
showing a default-device constructor. In the reused-host run it creates private
aggregate **144** with USB input 94 and **Mac mini output 73**. In cycle 0 the same
AUHAL receives **73 → 79** at 15:26:09.609394, then **79 → 144** at 15:26:09.611109;
IO starts on `CADefaultDeviceAggregate-99048-0` at 15:26:09.786500. Cycle 1 repeats
**73 → 79 → 144**, then IO on the same aggregate. The eight exact timestamped
messages are preserved in `route-stage-events.jsonl`; the complete own-process
log remains on the mini, not committed. Thus checking only the setter/readback
before graph setup misses the later default aggregate selection.

This is a demonstrated running-route defect for these soundless lifecycles.
It does not prove the exact call that installs the aggregate, retroactively
identify the physical speaker in every old acoustic trial, or explain every
calibration fluctuation. In particular, the old conclusion that identical
constructor/setter logs excluded a route problem is not supported. The v1
external system-volume change remains observed evidence, but its acoustic
association does not certify LG routing.

### Calibration-only acoustic attribution (15:35 PST)

A single additional bounded discriminator (seed 1205, `--calibrate-only`, not a
pilot or seed-203 retry) checked whether the soundless route result persists
when PCM is actually enqueued. Fresh daytime/HID/quiet/no-existing-app checks
passed; default volume was written to 90 once, observed throughout, and restored
from 90 to prior 35. No source, default-device, service or TCC change was made.
The app returned `calibration only: snr_min_db=37.405`; it does not have a
confirmation inventory and was not scored as one.

The observer retained 33 samples. During the conservative interior of the
calibration-tone phase, **10 active-output samples all list [73]**, not LG.
That interval is 23:35:14–23:35:16 UTC, excluding the entire uncertain second at
the preceding phase boundary because phase wall times are rounded to seconds.
Across the run there are 22 active-output samples listing [73] and nine listing
[73,79]. Native logs distinguish the engines: the duplex AUHAL selects 73 → 79 →
private aggregate 144 and starts input/output on the USB+Mac-mini aggregate at
15:35:11.642523; the later **separate stimulus engine** selects 73 → 79 and starts
output directly on the LG UID at 15:35:16.283360. The [73,79] process lists appear
only in this later portion. Exact event excerpts and phase/progress records are
under `route-observer-calibration-run89f04e07/`.

Thus this calibration run has duplex word tones on the default Mac mini path
while the separate user-stimulus engine uses LG. This is direct new acoustic-
phase route evidence, not just constructor logging or an inference from the
system-volume command. It does not retroactively measure the output of every
historical trial, explain the per-frequency calibration variability, or clear
any acoustic failure. The intended single-rig pinning is not achieved.

**Next discriminator/fix:** localize graph-stage output changes in
`AVDuplexEngine.start` (node creation, voice-processing configuration, graph
connection/prepare/start). Verify a route-selection fix with a bounded soundless
run plus the external process-device observer, requiring actual LG output while
retaining the validated USB input; do not change system defaults as a workaround.
Any rebuilt executable needs a fresh owner-terminal original-identity signature.
A public AudioKit discussion, [device-selection limitations #2130](https://github.com/AudioKit/AudioKit/issues/2130),
also describes AVAudioEngine's single duplex-device/default-aggregate behavior;
it is background, not a proof of this run or permission to copy implementation.
Do not assume that moving the setter alone fixes the engine's cached aggregate.
A private per-graph explicit-pair aggregate is a candidate design to evaluate,
not an implemented/approved fix: it would need owned lifetime and partial-start
cleanup, exact physical input/output UID membership, no system-default mutation,
and independent native route observations, including the AEC path's existing
semantics. Do not claim a selection-order fix, aggregate ownership change, or callback
starvation mechanism without executing the matching native test. Only after the
actual rig is correct and remaining calibration/capture issues are grounded may
one fresh guarded seed-203 proof run. Detectors, thresholds and all failed
attempts remain unchanged. PR #228 has no merge clearance.

## Graph-stage localization source (run `a486452f`)

[Protocol and named tests](diagnostics/route-stage-localization.md) describe new
opt-in `FACE_AUDIO_ROUTE_TRACE=1` AU readbacks at graph-setup boundaries. Source
`3805e4a363be786581f2b25c8b74433f907271db` does not fix or change route selection.
It avoids prematurely materializing nodes just to observe them, retains getter
status/size, and requires the external physical-route observer to interpret the
readbacks. No new binary has been signed or launched in this run. No sound,
volume write, system-default mutation or TCC change was made.

Native tests actually executed on initial source `fd96f431`: 19 Swift Testing
cases (4 new `RouteStageTraceTests` plus 15 existing device-selection cases) and
2 XCTest capture-progress cases, all passed; rc=0. Its obsolete release-build
lock waiter was then interrupted (rc=-15, **not a build result**) to refine stage
coverage before signing. Only this card's process group was terminated; the
unrelated shared Swift lock owner was not touched.

Final-source job `W/route-stage-v2-runa486452f.sh`, PID 44748, runs the same native
test selection then release build through the normal shared Swift shim, with a
1200-second lock-wait cap per command. Read `route-stage-v2-{tests,build}-runa486452f.{log,rc}`
before proceeding; at 15:50 PST it was still queued behind another owner's job.
Do not interpret a lock wait, timeout or zero-test subsection as native validation.
Do not change the mini checkout while this job is active. W remains
`/Users/daveey/.hermes/kanban/workspaces/t_01a21f98abd81602`.

The 32 Python acoustic tests passed, the 39-file prior-route evidence manifest
verified, and the unchanged frozen CLI reproduced the same four failed checks.
Independent delegation again failed with the `class:standard` model-entitlement
error; no new independent source review is claimed. Seed203 stays FAILED and
PR228 stays draft/unmerged. After successful final-source native tests/build,
a NEW hash-pinned owner-terminal original-identity signature is required for
the bounded two-cycle soundless localization run. The existing good signed
f3d6876 bundle and old signing script are not to be rerun or overwritten.

## Review and CI

An independent review approved production/checker head `71830830` with no blocking
source findings and 32 passing Python tests. A separate independent investigation
of evidence head `64a48aa9` reproduced all four frozen-check failure messages and
confirmed that no passing confirmation or merge clearance is established. Neither
review substitutes for a final exact-head review after any code changes.

At 2026-12-01T18:05Z the Swift job in Actions run `46569265195` remained queued for
`[self-hosted, macOS, coglet-mac]`; all three registered Coglet Mac runners were
offline. Their existing services were not restarted or re-registered. Other checks
on `71830830` were green. PR #228 remains draft/unmerged; CI must be rechecked at
the final head, and this card must not be completed on these results.

## SHA-256

- Frozen thresholds: `e1379d5ddf5f289c763e7c06b3d45ec395405753e67e221e2d144d3a0b08f776`
- Guarded runs.jsonl: `62dfcd34cd360994ec6075da549e08df6c9638d044507af92945f93b53db7001`
- Guarded session.json: `92bf6736782fdf149e3abc6ad5e755e0b38dfecf29586960200f405bb1d63b57`
- Volume guard log: `7f05f24022ab791441fef1902f49946b3d5e080311af2087b92a14dbf26e7cd7`
- Frozen check output: `425754816cc60f80bc4760c775d99c1da277244e37a298a7bd601b49511695cd`
