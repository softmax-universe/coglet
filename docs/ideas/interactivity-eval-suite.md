---
status: in-progress
priority: medium
source: https://thinkingmachines.ai/blog/interaction-models/
created: 2026-12-29
---

# Interactivity, Timing & Visual Proactivity Harbor Eval Suite (via `cogent-bench`)

- **Runner / Observatory:** `Softmax-Universe/cogent-bench` (project-agnostic; **zero code changes required** — loaded via `--library` / `projects.json`)
- **Inspiration:** Thinking Machines Lab, *Interaction Models* (`FD-bench`, `TimeSpeak`, `CueSpeak`, `RepCount-A`, `ProactiveVideoQA`) + `coglet`'s rolling turn-latency telemetry ([docs/turn-latency.md](../turn-latency.md))

## Problem / Motivation

`cogent-bench` evaluates autonomous Harbor DAG tasks (the Factory/Worker half of Cogent), and `coglet` instruments rolling turn latency (`submit_to_ack_ms`, `submit_to_first_reply_ms`, `submit_to_first_action_ms`), but we have no Harbor eval suite measuring **real-time interactivity, barge-in honesty, non-blocking background mission survival, or proactive timing windows** (the Face/Presence half of Cogent).

`cogent-bench` already supports arbitrary `[metadata] type = "interactivity"` rollups, `subRewards`, and `replayTape`/`video` artifacts—with one strict ingest invariant (`cogent-bench:src/ingest.mjs:278`): **every `subRewards` value must be a finite number in `[0, 1]`** (raw millisecond p50/p95 metrics belong in `reason` or task artifacts).

## Proposed Design

Add a Harbor task library at `evals/harbor/interactivity/` in `softmax-universe/coglet` (`type = "interactivity"`, all `subRewards` normalized to `[0, 1]`):

1. **`turn-latency-and-ack`**: Drives scripted turns and scores `submit_to_ack_ms` / `submit_to_first_reply_ms` from `coglet`'s `turn.latency` snapshots against budgets (`subRewards`: `ack_p95_score`, `first_reply_p95_score` in `[0, 1]`; raw ms in `reason`/artifacts).
2. **`barge-in-heard-honesty`**: Injects mid-utterance barge-in into a scripted speech timeline and verifies persisted `FaceCoglet` / `runtime.heard` history contains *only* heard spans (ADR-0010) with zero hallucinated unheard text.
3. **`async-background-survival`** *(regression-tests ADR-0077 detached handoff + `interaction.inject_context`)*: Triggers a 10 s background coglet mission, injects 2 follow-up user turns + 1 barge-in during execution, and scores: (a) immediate conversational replies, (b) mission not cancelled, (c) completion woven back via `interaction.inject_context`.
4. **`timed-proactive-audio`** *(TML `TimeSpeak` / `CueSpeak` analogue)*: Streams timestamped audio/event fixtures requiring both semantic match AND delivery inside `[t_start, t_end]` (score `0` if either fails).
5. **`visual-proactivity-stream`** *(TML `ProactiveVideoQA` / `RepCount` analogue, paired with ADR-0078)*: Streams a recorded window video fixture with silent intervals and a visual state change, grading timely proactive interjection without an audio trigger.

## Acceptance Criteria

- [x] `node bin/cogent-bench.mjs validate --library ../coglet/evals/harbor/interactivity` passes cleanly.
- [x] First 3 tasks (`turn-latency-and-ack`, `barge-in-heard-honesty`, `async-background-survival`) run as scripted offline probes via `cogent-bench run --executor local`, emitting valid `[0, 1]` `subRewards`.
- [ ] Inspect these runs in `cogent-bench serve` Observatory (not native/live qualification).
- [ ] Add timed proactive audio and visual proactivity tasks.

## First slice

The [local library](../../evals/harbor/interactivity/README.md) uses production
Face wake handling and runtime latency/heard leaf modules with scripted adapters,
a router and an executor. The background timeline advances ten logical seconds;
it does not contact a live service or wait ten wall-clock seconds. Prebuild the
Rust driver before running the 60-second Harbor verifiers. Raw latency and heard
state evidence stays in verifier logs; no replay/video is uploaded. Provider,
audio-device and authenticated live-router qualification remain outside this
first deterministic suite. No `cogent-bench` changes are needed.
