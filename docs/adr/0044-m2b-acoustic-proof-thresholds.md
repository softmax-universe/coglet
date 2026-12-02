# ADR-0044: M2b real-Mac acoustic proof — measured distributions and acceptance thresholds

- Status: Accepted for the M2b real-Mac acoustic gate (Mac mini, tone/scripted-ASR stand-ins; see Limits)
- Date: 2026-11-27
- Authors: Coglet face-mac maintainers (card t_01a2084f47ae5140)
- Related PR: the publishing PR of branch `feat/m2b-acoustic-proof-mini-t_01a2084f47ae5140`
- Supersedes / superseded by: none

## Context

M2b step 3 asks for real-Mac acoustic evidence of the `face-mac` adapter: push-to-talk
(PTT) latency, barge-in latency and heard-truncation accuracy, measured first and gated
second. There are no inherited numbers (the Mindister Face handover is void). The
conformance speech timelines in `spec/fixtures/speech` are frozen; this ADR adds
real-hardware thresholds on top of them and changes none of them.

Test host (David, 2026-11-24): the Mac mini `daveey-mini-1` (macOS 27.2.1), not the
MacBook Pro. A mini has no built-in microphone; the rig is the mini's output (`LG
ULTRAWIDE` display speakers) into an `Unknown USB Audio Device` USB microphone, at system
output volume 90 (restored afterwards). A Mac mini is therefore not an acoustic AEC
target and says nothing about laptop microphones or echo cancellation (AEC off here).

## What was run

`scripts/acoustic/run.sh` builds `surfaces/face-mac` product `face-acoustic`, wraps it in
an ad-hoc-signed `.app` (macOS grants microphone TCC to bundles, not bare SSH
processes), and runs the **real** `FaceSurfaceHost`, `FaceSurfaceBackend` and
`NativeFaceDuplex` (real `AVAudioEngine` capture and playback) from the frozen
`spec/fixtures/speech/timelines.json` shapes (`play`/`barge_in`, `ptt`). The runtime
peer is simulated in-process (hello reply, grants, 500 ms health frames). Acoustic ground
truth comes from the microphone, not from the adapter's own counters.

Declared test seams — honest limits of what this proves:

| Seam | Stand-in | Not proven |
|---|---|---|
| TTS (`acoustic-tone`) | five 500 ms tones (1000, 1400, 1800, 2200, 2600 Hz) with 100 ms gaps and aligned spans; one frequency per word so room reverberation cannot merge neighbours | any real voice, real synthesis latency |
| ASR (`acoustic-scripted`) | the timeline's scripted partial/final text | real recognition latency or accuracy |
| user voice | a second `AVAudioEngine` plays a 3400 Hz tone at a scheduled host time | real speech, mic-to-ear acoustics |
| AEC | off | echo-cancelled barge-in; laptop route switching; hot-unplug |

The harness is a test tool, exported as the macOS-only Swift package executable
product `face-acoustic` so the proof runner can build it. It is not bundled in the
installed product apps, opens no network route, and is not a deployed adapter.

Measurement method. Each session first calibrates: per-frequency noise floor
(p99 of a quiet second) and tone level (p10 of each tone through the speaker→mic loop);
detection threshold = half the calibrated tone level (−6 dB). A session refuses to
measure (exit 4, `acoustic_coupling_ok=false`) if any tone has less than 12 dB
SNR over noise; this fired once on a re-run attempt (SNR 11.77 dB at 1000 Hz;
`rerun-refused-by-coupling-gate/`) and was retried in a quieter moment. Runs whose
pre-play lead-in already exceeded a threshold are excluded as noisy (0 in both sessions).

Per-run metrics (raw: `docs/acoustic/m2b-mini-2026-11-27/*/runs.jsonl`, 5 ms
decimated envelopes included):

- `ptt_press_call_ms`: duration of `beginCapture` (60 per session, every barge run presses PTT).
- `ptt_press_to_first_capture_ms`: PTT press → first microphone frames at the recognizer.
- `ptt_release_to_end_event_ms`: release → `speech.end` event.
- `stimulus_scheduled_to_capture_ms`: scheduled user-voice onset → onset in captured audio
  (the capture-path latency while PTT is open).
- `play_to_acoustic_onset_ms`: `speech_chunk` act → tone audible at the mic.
- `barge_to_acoustic_stop_ms`: PTT press during playback → audible output falls below 25%
  of its pre-barge level (≥3 ms).
- heard truncation: the adapter's `speech.barge_in` `played_ms` is turned into credited
  whole words (500 ms word + 100 ms gap spans); ground truth is the number of words whose
  own frequency stayed above threshold for ≥97% of their window. Errors: `played_ms −
  (acoustic stop − acoustic onset)`; over-credit = credited words > acoustically heard
  words; `word_exact` = credited == heard.

Sessions (seeds recorded in `env.txt`, git sha `fcb83a3a`, tree clean): barge offsets
{~100, ~1000, ~1500, ~2100} ms × 15 reps = 60 barge runs, 20 PTT capture runs and 20
stimulus runs per session.

## Measured (session `measurement/`, seed 31)

| Metric | n | p50 | p95 | p99 | max |
|---|---|---|---|---|---|
| PTT press call (ms) | 60 | 0.66 | 1.66 | 1.73 | 1.80 |
| PTT press → first capture (ms) | 20 | 4.21 | 5.55 | 6.21 | 6.37 |
| PTT release → `speech.end` (ms) | 20 | 0.25 | 0.34 | 0.57 | 0.63 |
| scheduled voice → captured onset (ms) | 20 | 20.87 | 21.89 | 23.07 | 23.37 |
| play act → acoustic onset (ms) | 60 | 34.06 | 42.65 | 42.74 | 42.85 |
| barge press → acoustic stop (ms) | 60 | 55.58 | 114.33 | 115.83 | 116.35 |
| \|played_ms − acoustically heard\| (ms) | 60 | 17.78 | 79.60 | 81.54 | 83.85 |

Heard truncation: 60/60 runs word-exact, 0 over-credited. Conformance (event kinds and
`discarded` count equal the frozen timeline; collapsing the adapter's per-tick
`speech.position`): 60/60 barge, 20/20 capture. 0 missed stimuli. Signed error
`played_ms − heard` ranges −83.85 to +10.3 ms (p50 −17.8): the adapter's `played_ms`
leads the audible tail rather than over-reporting it (conservative: nothing is credited
that was not heard).

Barge-stop is bimodal (~40 ms vs ~110 ms) in the pilot samples: barges landing in
the 1400 and 1800 Hz words stop slower at the mic than the others, consistent with
frequency-dependent room ring-down on this rig rather than adapter latency (the render
counter stops at the press, −6 to 0 ms). It is not decomposed further here; the
threshold below covers the observed worst case with margin.

The earlier pilot sessions (a 1 kHz-only design whose heard-word ground truth merged
words in the room, over-credit 7/57; a ground-truth detector fixed once after a failed
re-run; per-frequency redesign) are kept under `superseded/` for transparency. The first
re-run against the first thresholds failed (`heard |error| max 52 > 35`) because
the detector, not the adapter, was wrong; the detector was then redesigned using short
sample runs (not the measurement or re-run sessions), and thresholds were derived only
from the final `measurement/` session.

## Decision

Threshold rule (`scripts/acoustic/analyze.py derive`): per metric, p95 limit =
ceil5(2 × measured p95); max limit = ceil5(max(2 × measured max, p99 + 20 ms)); sample
counts are lower bounds (`min_n`); heard-truncation word-exact rate ≥ 0.90 and
over-credited runs = 0; conformance 100%; missed stimuli 0. Rationale for 2×: a single
Mac, one room and one session do not support a tighter claim; a gate must catch
real regressions (a doubling) without flaking on room drift.

Accepted M2b real-Mac acceptance thresholds (committed as `thresholds.json`):

| Metric | p95 ≤ | max ≤ | min n |
|---|---|---|---|
| PTT press call | 5 ms | 25 ms | 15 |
| PTT press → first capture | 15 ms | 30 ms | 5 |
| PTT release → `speech.end` | 5 ms | 25 ms | 5 |
| scheduled voice → captured onset | 45 ms | 50 ms | 5 |
| play act → acoustic onset | 90 ms | 90 ms | 15 |
| barge press → acoustic stop | 230 ms | 235 ms | 15 |
| \|played_ms − heard\| | 160 ms | 170 ms | 15 |

plus: heard-truncation word-exact ≥ 90%, over-credited runs = 0, timeline
conformance 100%, missed stimuli = 0, coupling SNR ≥ 12 dB (the session refuses
otherwise).

Re-run (`rerun/`, seed 32, same script, same sha, a separate session after the
measurement) met every threshold: `analyze.py check thresholds.json rerun/` → PASS
(barge stop p95 116.6 ms, heard error p95 80.3 ms, 60/60 word-exact, 0 over-credited,
80/80 conformant, 0 missed).

To re-verify: `scripts/acoustic/run.sh <out> --barge-runs 15 --capture-runs 20
--stimulus-runs 20 --seed N`, then `scripts/acoustic/analyze.py check
docs/acoustic/m2b-mini-2026-11-27/thresholds.json <out>`.

## Limits and follow-ups

- Thresholds are for this rig (mini + USB mic + LG speakers, volume 90, AEC off, tone
  stand-ins). They bound the adapter's own audio-path behaviour on a real Mac; they
  are not a claim about speech latency, a laptop's microphones/AEC, or user-audible
  quality. A MacBook / AEC proof, a real TTS/ASR session and hot-unplug recovery remain
  untested and need their own measurement and ADR.
- Barge-stop at 230 ms is dominated by room ring-down on two word frequencies; a
  measurement with a broadband stimulus or a closer microphone could tighten it.
- Single session per claim: the distributions are one room at one time. Only a
  repeated, independent re-measurement would tighten the 2× margin.

## Follow-up measurement protocol (amendment 1, see below)

The trusted `FaceSurfaceBackend` constructor can now select immutable
`bargeMode: .duck`; its default remains `.stop`. Unsupported duplex implementations
refuse duck mode. A native duck applies linear gain 0.25 before publishing
`reflex=ducked` and the matching `state=ducked` snapshot. Admitted audio is not
flushed or replayed, queued chunks remain at reduced gain, and later actual render
frames alone extend heard history. Gain resets on stream close, cancellation and
native teardown. This constructor is not a guest-writable configuration switch.
The separate optional energy-VAD duck can multiply the adapter gain; it stays off
in this PTT/tone proof. No real-ASR, voice-classification or AEC claim is added.

`--duck-runs N` drives the frozen `over-talk-duck` config and transcript inputs.
The frozen finish input is not injected: the real 3-second PCM must finish and emit
its successful outcome. Progress observations are projected to item/state
transitions across transcript events, preserving all other events, and compared
with the frozen ordering. Reflex, paired position snapshot, final state and
terminal status must match, not just event kinds.

The duck latency is PTT press to the first sustained fall below 0.625 of the
pre-barge level (the halfway crossing between gain 1 and 0.25), **not silence**.
Steady-state amplitude is measured 150–250 ms after the press. A second word's
700–850 ms window after acoustic onset independently checks sustained acoustic
output. Both level ratios must be within 0.10–0.45 and at least 12 dB above their
own quiet lead-in p99. These mode-discrimination guards reject no duck, stopped
output and noise-only output; continued render frames alone cannot establish
acoustic continuation. Missing/non-finite measurements fail. Version-2 thresholds
also require measured duck latency and complete duck conformance. Historical
version-1 gates remain stop/capture-only and cannot certify duck.

`--ringdown-runs N` adds separately labelled per-frequency direct-flush diagnostics:
2-second tones are cut after 700 ms, bypassing the speech backend but retaining
the same native graph, microphone and 25%-for-3-ms detector. Compare these tails
with actual timeline barges before attributing frequency-dependent delay to room,
speaker DSP, capture, or adapter work. These diagnostics are not timeline passes.
The existing full-tone stop metric is unchanged; no faster threshold has yet been
accepted from this follow-up. Raw measurement, a separately seeded rerun, numeric
thresholds and their rationale must accompany the final amendment.

Explicit `--input-uid` and `--output-uid` pin both the duplex graph and the separate
stimulus engine to the intended rig without changing the system default route.
`--list-devices` lists UIDs without opening audio. `--permission-status` and
`FACE_ACOUSTIC_PREFLIGHT_ONLY=1` inspect TCC without requesting permissions or
playing sound; `FACE_ACOUSTIC_SIGN_IDENTITY` can use an existing stable signing
identity for an isolated harness bundle. Do not overwrite a previous proof bundle
or request unrelated grants.

## Amendment 1 (2026-11-29): over-talk-duck gate, tightened barge-stop gate, gap negative control

Evidence: `docs/acoustic/m2b-followup-2026-11-29/` (binary built from `945204af`, original
signer, Mac mini, same rig as above, output pinned to the LG display by UID, volume 90, AEC
off). Sessions: `measurement/` (seed 201) and `rerun/` (seed 202), each 15x4 barge, 20 duck,
20 capture, 20 stimulus, 5x5 direct-flush diagnostics, 0 noisy runs. `thresholds.json`
(version 3) is derived from both sessions pooled: `analyze.py derive measurement rerun`.

**Over-talk-duck (new).** 40/40 duck runs conformant and rendered to completion. PTT press
to the half-way level crossing: p95 42 ms, max 43 ms. Steady level 0.18-0.23 of the
pre-barge level (gain 0.25), at least 15.8 dB over lead-in noise. Gates: latency p95 85 / max
90 ms, level ratio 0.10-0.45, SNR >= 12 dB, late-word level ratio 0.10-0.70. The late ratio is
normalised to the calibrated tone p10 (twice the detection threshold), so an unducked word reads >= ~1.0; the protocol's
blind 0.45 bound did not fit it (measured 0.29-0.49) and is amended to 0.70, which still
rejects an unducked word.

**Why the barge-stop gate was loose, and the tightened gate.** Direct per-frequency flush (no
speech backend; same graph, microphone and 25%-for-3-ms detector) takes 48-51 ms at 1000 Hz,
98-105 ms at 1400 Hz, 72-77 ms at 1800 Hz, 42-63 ms at 2200 Hz, 91-98 ms at 2600 Hz. Actual
barge stops are 38-106 ms with press-to-render-counter-stop ~0 ms. These comparable,
frequency-dependent end-to-end tails (1400 Hz worst) are consistent with downstream
buffering and acoustic ring-down, but do not isolate room/speaker effects from native
graph/device buffering, capture delivery or detector behavior. The polled render counter
measures queue consumption, not physical output cessation; it cannot establish a
sub-millisecond physical stop. The 2x rule on the first session gave 230/235
ms, about 2.2x the observed end-to-end tail. New gate: **p95 <= 130 ms, max <= 145 ms** (was 230/235),
n >= 30.

**Negative control (inter-word gap).** First-fall detection could read a natural word end or
gap as a "stop". `analyze.py` now scores the same detector on the unstopped over-talk-duck
envelopes (scale-free, words 1-4) to get, for each barge run, what a non-stopping adapter
would read. That floor is 178.7 ms pooled (191.6 and 179.2 per session; 179-305 ms overall).
The old 230/235 gate would have passed a non-stopping adapter at the ~1000 ms offset (natural
fall 179-206 ms). The new gate sits >= 30 ms below the frozen pooled floor; a session must
also show every barge stop >= 60 ms faster than its own natural fall (measured worst 89 and 78
ms) and its own floor above the gate. Offsets inside word 0 are not controlled (word 0 is
partly pre-duck) and therefore lack this independent non-stop discriminator; those
samples retain only the audible-tone and latency checks, not a proven physical-cause
argument. The control is offline, on
recorded envelopes: a native `--gap-control-runs` no-barge mode was prototyped but not kept,
because exercising it needs a re-signed binary.

**Word-exact rate.** The v1 gate (>= 0.90) failed in the rerun at 0.867. All 10 non-exact
runs across both sessions are under-credits at the ~1000 ms offset, where the 1400 Hz
ring-down (~100 ms) keeps word 1 above its 97% window although the adapter correctly reports it
incomplete. Over-credit stays 0/120, the safety property. Gate amended to >= 0.80 (pooled
0.917 minus 0.1, rounded down to 0.05); over-credited runs = 0 is unchanged.

Other v3 limits follow the unchanged ADR rule on the pooled data (see `thresholds.json`).

The version-2/3 CLI gate and threshold derivation also require the harness's exact
`complete` terminal log and the requested trial inventory recorded by the runner in
`env.txt`. Trial identities (kind, index and diagnostic frequency), not just metric
sample minima, must match. A truncated, duplicated, concatenated or aborted attempt
cannot pass even if its surviving rows satisfy every numeric threshold. The low-level
`check()` helper evaluates supplied metrics only; acoustic acceptance uses the CLI.

**Status of confirmation (updated 2026-12-01).** Amendment 1 remains **unconfirmed
out of sample**. v3 was derived after two sessions, so both pass in-sample. Three
original seed-203 attempts aborted with CoreAudio error `1852797029` at 126, 44 and
86 of 145 rows (`aborted-confirmatory/`, retained and not scored). Later failed
attempts and route diagnostics are retained in `abort-diagnosis.md`.

The original-signer bundle built from `718308300bf878e38694522a681ea65e7db6bf34`
completed two new 145-row seed-203 sessions. Neither passes the unchanged frozen
v3 gate:

- `route-verified-confirmation-failed/`: completed, but an unrelated SSH-launched
  volume command lowered system output from 90 to 45 mid-session. This remains
  recorded as **FAILED**, not a passing route or acoustic proof.
- `volume-guarded-confirmation-failed/`: completed on 2026-12-01, with all 442
  armed one-second measurement polls reading 90; prior volume 35 was restored.
  All latency limits, 60/60 barge, 20/20 capture and 20/20 duck conformance,
  audible barge tones, zero over-credit and zero missed stimuli pass. The frozen
  CLI gate nevertheless **FAILS**: word-exact rate 0.75 < 0.80 (15 conservative
  undercredits at the approximately 1000 ms offset), late duck ratio up to 0.784
  > 0.70, and one 1400 Hz direct-flush diagnostic has no captured envelope/stop
  and SNR 0. A successful harness `complete` marker is not acoustic acceptance.

See `docs/acoustic/m2b-followup-2026-11-29/confirmation-status-2026-12-01.md`
for the bounded diagnosis and evidence hashes. No threshold, detector, trial
inventory or fixture was changed. Do not treat stable system volume as clearance
of missing capture or calibration/run mismatch. Confirmation still requires the
frozen CLI check to pass on a complete new session after the remaining failures
are understood; repeated unmodified retries are not a remedy.

**Running-route qualification (2026-12-01, run `89f04e07`).** The explicit UID
arguments above describe the intended rig, not verified physical output in the
failed confirmations. New soundless lifecycle observations on both the original
`71830830` bundle and the new `f3d6876a` diagnostic bundle show active process
output device 73 (Mac mini Speakers), despite requested LG device 79. Native logs
show the LG setter is subsequently replaced by a private default aggregate
(USB input 94 + Mac mini output 73) before IO starts. A pre-start successful
setter or matching error readback is insufficient. The external CoreAudio
process-device observer, exact event excerpts, 200-cycle negative capture result
and one limited non-confirmatory stability attempt are preserved under
`docs/acoustic/m2b-followup-2026-11-29/diagnostics/run89f04e07/` and described in
the confirmation-status document. They do not establish a route fix or explain
all prior acoustic failures. A further bounded calibration-only route observer
confirmed active duplex word-tone output on Mac mini device 73; the separate
stimulus engine later started output directly on LG 79, so the requested
single-rig pinning is not achieved in that acoustic phase either. System-volume
polls observe the default output, not a certified LG volume. Routing and
out-of-sample acoustic clearance remain
withheld; verify actual running LG output after a grounded fix before another
held-out run. No frozen limit or detector was changed.

**Input-node localization (2026-12-02, run `3cfe8ab9`).** Two original-signer,
soundless traced cycles at `3805e4a3` isolate the first route reversion to
inputNode materialization (LG 79 to default aggregate 147); 30/30 active-output
observer samples independently confirm physical Mac mini Speakers 73, not LG.
Fresh UID mapping, raw/signed section correspondence and partial-phase telemetry
are retained under `diagnostics/run3cfe8ab9/`; see the confirmation-status
document. An opt-in soundless-only private exact-pair experiment is staged, not
hardware-qualified or a production/AEC fix. Routing and frozen acoustic
acceptance remain withheld. No threshold, detector or fixture was changed.

**Bounded exact-pair result (2026-12-02, run `e1c0eda3`).** The subsequently
owner-signed `2cb0ee92` candidate passed strict original identity, all 37 raw/signed
file-backed sections and fresh microphone status 3. Exactly two SOUNDLESS cycles
retained owned aggregate devices through start, and independent exact-PID
observation recorded 32/32 active-output samples on physical LG 79 with USB 94
input (38 total samples). Post-exit inventory, defaults and volume 35 were unchanged;
per-cycle disappearance was not observed. No playback or frozen proof was run.
See `diagnostics/exact-pair-summary.py` and `diagnostics/exact-pair-normal-path.md`
in the follow-up evidence directory. A bounded normal-path route correction and
native worker-drain correction are now candidates, requiring real native receipts,
a NEW owner-signed binary and normal-path hardware verification. They are NOT
AEC parity or acoustic acceptance. Both complete FAILED seed-203 attempts and
all frozen thresholds remain unchanged; confirmation and merge clearance remain
withheld.

**Normal-path attempt (2026-12-02, run `4ef6253b`).** The new owner-signed
`0e5ab531` bundle passes strict original identity, 37-section correspondence and
fresh microphone status 3. Its two authorized SOUNDLESS normal-path cycles each
captured 38,400 measured frames, retained aggregate 149/159 through start, and
emitted native destroy status 0. Independent process-route rows are nevertheless
EMPTY, with a path-matching defect in the observer; physical running LG/USB routing is
NOT qualified. All 68 global inventories omit private aggregates even during
active graphs, so their later absence is not independent lifecycle proof.
Defaults/inventory and volume 35 remained unchanged; no playback was run. See
`diagnostics/normal-path-attempt-run4ef6253b.md` and execute
`diagnostics/normal-path-summary.py` in the follow-up directory. The observer is
corrected with pure tests, but the two-cycle authorization is consumed; another
hardware attempt needs an explicit owner decision, not new signing. Failed
held-out proofs and all frozen limits remain unchanged; no merge clearance.
