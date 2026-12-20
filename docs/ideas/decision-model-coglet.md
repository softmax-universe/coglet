---
status: idea
priority: medium
issue: 343
source: LumineResearch/Lumine2
created: 2026-12-03
---

# DecisionModelCoglet: a Real-Time Observation→Action Model as a Coglet

- **Tracking issue:** [#343](https://github.com/softmax-universe/coglet/issues/343)
- **Reference:** Lumine 2 — [project page](https://www.lumine2-ai.org/),
  [code](https://github.com/LumineResearch/Lumine2),
  [weights](https://huggingface.co/LumineResearch/Lumine2),
  [technical report](https://arxiv.org/abs/2612.02332); TypeSafe
  [Jev](https://docs.typesafe.ai/introduction) (System One typed decisions) and
  Softmax's Jev game players (`softmax-universe/softmax` `packages/jev/`) as
  the structured-state backend.

## Problem / Motivation

Coglets today decide in one of two ways: a Wasm policy (fast, small, written
or optimised code) or LLM calls through `llm.complete` (slow, general, text).
Neither covers **closed-loop control from rich observations**: playing a game
that only exposes pixels, driving a GUI, steering a controller with wheels and
a hand. Those need a trained decision model that runs every 30–200 ms for
hours, keeps its own short-term memory, and only occasionally needs the cogent.

Lumine 2 shows this works at full scale: a 9B vision-language-action model
completes Cyberpunk 2077 and Spider-Man 2 end to end, plays 30+ more games
(14 unseen), and runs in a 200 ms budget on one consumer GPU next to the game.
The cogent should be able to host such a model as a coglet, not as a special
case.

## Reference Implementation (Lumine 2)

- **Split:** a Windows *client* captures the screen (720p, 5 Hz) and injects
  keyboard/mouse (30 Hz); a Linux *server* runs the model behind an
  OpenAI-compatible API. The game-specific part is a **system prompt** (controls,
  mechanics) plus a one-line **instruction** ("progress through the main
  storyline").
- **Memory:** SASH, 24 s of recent frames plus 15 episodic thoughts
  (see [two-timescale attention context](two-timescale-attention-context.md)).
- **Modes:** *Adaptive Thinking* (thinks when needed, roughly every 12 s) and
  *Instant* (action only).
- **Placement:** local 5090 136 ms/step; remote H100 81 ms + 7 ms network;
  2× H100 65 ms. Same model, same client.
- **Logs:** every step's frame, thought, actions and timing in JSONL, for
  replay and debugging.

## Proposed Design

### The coglet

```idl
DecisionModelCoglet
  subscribes  observe.frame, observe.state, decision.goal, decision.stop
  needs       decide.step, act.keyboard, act.pointer, act.controller,
              memory.write, attention.request
  owns        (the action outputs it is granted, e.g. input.keyboard, input.pointer)

  on  decision.goal   DecisionGoal
      Set the instruction and game/app prompt; reset the recent window.
  on  observe.frame   Frame
      Add to the recent window; stage one decide.step if none is in flight
      (drop, never queue, stale frames).
  on  decide.step result
      Stage the returned actions; if it carried a thought, keep it as an
      episodic note and (every K notes) write it to memory.
  on  decision.stop   Release all held keys/buttons immediately.

DecisionGoal
  instruction   str          "Progress through the main storyline"
  profile       str          Prompt/profile id: controls, mechanics, safety rules
  mode          "adaptive" | "instant"
  budget_ms     u32          Per-step latency budget (default 200)

DecisionReport                      Sent to the attention (held unless present)
  progress      str           Latest thought, e.g. "objective is now X"
  stuck         bool          No progress for T seconds, or repeated deaths/loops
  help          str?          A question for the cogent
```

- **The model is an adapter.** `decide.step` is an adapter call like
  `llm.complete`: the request is (profile, instruction, notes, recent frames),
  the result is (actions, optional thought). Replies are recorded, so a replay
  never calls the model or the game again. Backends are catalog entries:
  - `vla.lumine2` — the open Lumine 2 server (OpenAI API), local GPU or rented H100;
  - `vla.hosted.*` — any provider VLA / computer-use model;
  - `choice.jev` — for structured state (`observe.state`), build a **menu of
    complete legal actions** and ask a System One model (TypeSafe Jev, or any
    model answering the same schema) one Choice question through
    [`decide.ask`](typed-decisions-system-one.md). The coglet owns legality and
    executes only an offered candidate; on low confidence or error it falls back
    to a scripted baseline. This is the pattern Softmax's Jev Coworld players
    already use, at 70–500 ms per decision with calibrated confidence.
  - `policy.wasm` — a distilled small policy for the cheapest, fastest path.
- **Observations and actions are capabilities, not pixels only.** The same
  coglet takes `observe.frame` (screen capture adapter) or `observe.state`
  (structured game state from a coworld/Mindister adapter), and emits keyboard,
  pointer or controller actions (wheels, hand). Grants limit which.
- **Two speeds in one coglet.** Pixel-level control (a VLA such as Lumine 2,
  every 200 ms) and strategic judgments (Jev: "is this objective done?", "which
  quest next?", "am I stuck?" as Noul/Choice questions over the attention
  notes, every few seconds) can run side by side. Jev's confidence decides
  when the coglet asks the cogent for help instead of a hand-set timer.
- **Presence fits it naturally** (ADR-0036). A decision-model coglet is
  normally *absent*: it plays on its own, sends progress in check-ins, and
  calls `attention.request` when stuck. When the user watches or the cogent
  takes over, it becomes present and its reports arrive live.
- **Safety.** `decision.stop` and the runtime kill switch release every held
  input within one step. Actions go through grant checks like any other
  action; a profile may restrict keys (no Alt+F4, no purchases).
- **Learning loop.** Step logs (frame refs, thoughts, actions, timing) are
  journal entries, so the optimizer can replay them, fork from any step, and
  gate a new profile or a distilled policy with `journal_replay` and
  `headless_game` before promoting it.

### Placement

The coglet itself is small and runs anywhere. The model backend runs where the
GPU is: on the user's machine next to the game (local adapter), or on a rented
GPU behind the router (remote adapter). The step budget, not the location,
decides which: the adapter reports its p50/p99 and the coglet falls back to
`instant` mode or a cheaper backend when it misses budget.

## Non-goals

- Training a VLA. We consume open or hosted models; distillation into
  `policy.wasm` is a later, separate idea.
- Changing the Wasm ABI or wire protocol. `decide.step` uses the existing
  adapter call path; frames travel as references, not inline payloads.
- Windows-specific input injection in coglet; capture/injection are platform
  adapters (Mac surface, X11/Linux, Windows) behind the same capabilities.

## Spike

Run the open Lumine 2 server on one rented H100 (TP=1, about 81 ms/step) and
drive a pixels-only game through a minimal `decide.step` adapter. Measure step
latency through the router, check-in behaviour, and replay of a recorded run.

## Acceptance Criteria

- [x] `DecisionModelCoglet` plays a scripted pixels-only test game through a
      mock `decide.step` backend; replay of the recorded journal reaches the same
      state hash with no backend calls.
      (`decision_stream::decision_plays_scripted_game_replays_same_hash`)
- [x] Stale frames are dropped, never queued: with a backend slower than the
      frame rate, actions always refer to the newest frame.
      (`decision_stream::stale_frames_dropped_never_queued`,
      `slow_backend_actions_always_name_newest_frame`,
      `newest_frame_in_same_batch_invalidates_older_reply`)
- [x] `decision.stop` releases all held inputs within one step (test).
      (`decision_stream::decision_stop_releases_held_inputs`,
      `stop_releases_inputs_held_across_steps_in_one_wake`)
- [x] Absent coglet: progress reports are held for check-in; `stuck` reports and
      `attention.request` are delivered per ADR-0036 rules.
      (`decision_stream::reports_held_for_check_in_and_stuck_requests_bypass_mock_router`
      drives the ADR-0036 presence oracle; `absent_coglet_reports_stage_and_only_stuck_or_help_escalate`
      covers the stage/escalate matrix. Mock router only, not native serving-router qualification.)
- [ ] Spike report with measured p50/p99 step latency for a real backend
      (Lumine 2 on one H100) through the router.
