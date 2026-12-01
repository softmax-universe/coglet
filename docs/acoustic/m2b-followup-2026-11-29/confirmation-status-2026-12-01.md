# Seed-203 confirmation status: FAILED, not merge clearance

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
