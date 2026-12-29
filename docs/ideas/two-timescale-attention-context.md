---
status: in-progress
priority: medium
issue: 342
source: LumineResearch/Lumine2
created: 2026-12-03
---

# Two-Timescale Attention Context (SASH-style) for the Router / Fast Loop

- **Tracking issue:** [#342](https://github.com/softmax-universe/coglet/issues/342)
- **Reference:** Lumine 2 — [project page](https://www.lumine2-ai.org/), [code](https://github.com/LumineResearch/Lumine2) (`server/docs/ARCHITECTURE.md`), [technical report](https://arxiv.org/abs/2612.02332)

## Problem / Motivation

The router is the cogent's fast loop and attention
([ADR-0040](../adr/0040-hubs-and-coglets-on-unforged.md),
[ADR-0036](../adr/0036-distributed-cogent-and-presence.md)). It receives a
continuous stream from present coglets (Face speech events, app events, game
state) and must answer within each coglet's latency budget, for sessions that
last hours. Today nothing says what the model-driven router keeps in context:
the whole transcript grows without bound, and token-count compaction cuts at
arbitrary points and stalls the loop while it summarises.

## Reference Implementation (Lumine 2)

Lumine 2 is a 9B model (Qwen3.5-9B base) that plays full-length AAA games in
real time from pixels (720p at 5 Hz in, keyboard and mouse at 30 Hz out). Its
**Sliding-And-Sawtooth Hybrid (SASH)** context has two timescales inside a 128K
window:

1. **Recent window (sawtooth).** Up to 24 s of raw frames. The window is
   **emptied each time the model writes a thought**, or when it is full.
2. **Episodic thoughts (sliding).** Up to 15 short natural-language thoughts
   ("the objective is now X; I'm out of ammo, find cover and reload"). Each new
   thought pushes the oldest out, so the thoughts span several minutes.
3. **Thinking is adaptive and never blocks the world.** The model thinks only
   when needed (about every 12 s in live play); routine steps are action-only
   and hold a 200 ms budget (136 ms mean, p99 187 ms, 99.6% within budget on one
   RTX 5090 shared with the game).
4. The serving engine keeps the KV cache aligned to this structure, so the
   context never needs a full recompute or a blocking summarisation pass.

The report's main finding: low-level control is no longer the bottleneck;
**multimodal memory and in-context learning** are.

## Proposed Design

1. **Attention context = system prompt + episodic notes + recent window.**
   The model-driven router (and any LLM-backed coglet with a latency budget)
   builds each step's prompt from three parts only:
   - the system prompt and the current presence (`Presence` from ADR-0036);
   - up to `N` **episodic notes**, short first-person thoughts the router
     itself wrote, oldest dropped first;
   - the **recent window**: raw events from present coglets since the last
     note, capped by time and by tokens.
2. **Writing a note resets the recent window.** A note is an ordinary step
   output (`attention.note`), recorded like any other output, so replay
   reproduces the exact context of every step. The events it summarises are not
   lost: they stay in the journal and are available to the memory coglet.
3. **Adaptive thinking.** Most steps are fast (route, answer, act) and stage no
   note. A step writes a note when the situation changes: a goal changes, a
   check-in arrives, presence changes, the window is full, or a fixed step
   count passes (Lumine's `--force-thinking-steps`). The "has the situation
   changed?" check is a natural one-question Noul through
   [`decide.ask`](typed-decisions-system-one.md) (System One model such as
   TypeSafe Jev, 70–500 ms, calibrated), instead of a hand-written rule or a
   text LLM call. Note-writing must not
   block the next fast step; a slow step may run beside the fast loop and its
   note joins the next step's context.
4. **Long horizon lives in the memory coglet.** Notes that fall off the sliding
   window are written to memory (`memory.write`, tagged `attention.note`), and
   the router queries memory when it needs older context. This composes with the
   [narrator diary](narrator-diary-and-run-aligned-compaction.md): the diary is
   cogent-wide, attention notes are the router's own working memory.
5. **Budgets per tier.** Each coglet manifest may declare `context.recent_ms`,
   `context.recent_tokens` and `context.notes_max`, so a voice-heavy router and a
   game coglet can pick different windows.

## Non-goals

- No change to the wire protocol or the Wasm ABI; notes are ordinary outputs.
- No custom serving engine. Prefix-stable prompts (system + notes first) are
  enough to get good KV-cache reuse from standard providers.

## Shipped so far

- `sdk/surface-rust/src/attention_context.rs` with `recent_tokens`/`notes_max` budgets; `sdk/surface-rust/tests/attention_context.rs` covers bounded prompts over a 2-hour session, a note emptying the recent window, evicted notes reaching memory before drop and frozen-trace replay of exact contexts.
- `coglets/fast-loop/src/attention.rs` runs the same state as an opt-in guest integration driven by `attention.command` inputs, and drops an evicted note only after a successful `memory.write` outcome. `coglets/fast-loop/tests/attention_context.rs` covers that and a replay of a 2-hour recorded session.
- `local_voice_dispatch_while_note_is_in_flight` in the same file reports p99 for 1,000 local guest inbox dispatches with a note outstanding and asserts it is under 200 ms. It times native test-host code only: no compiled Wasm, provider, model or real voice.
- With `"router": true` in `/code/attention.json`, the reference router's concierge request is built from this state alone. The same test file checks its sources, its size bound over a 2-hour scripted session and exact replay of every request.
- `router_voice_timeline_p99_while_note_is_in_flight` reports p99 for 1,000 scripted utterances (window event plus router step that stages the request) with a note outstanding, and asserts it is under 200 ms. It times the native test host only: no compiled Wasm, provider, model or real voice.
- `router_voice_timeline_through_compiled_guest_stages_the_native_requests` (`coglets/fast-loop/tests/attention_context/compiled.rs`) runs the same timeline through the compiled guest on the runtime's engine (WAMR interpreter, fresh instance per wake, module already loaded). Its 1,000 staged requests and final guest files match the native run exactly. No production change was needed.
  One release-profile run on `daveey-mini-0` (Apple M1, macOS 27.2, Rust 1.100.0), base commit `19318581` plus this test, with `cargo test --locked --release -p coglet-fast-loop-reference --test attention_context -- --nocapture --test-threads=1`:

  | Router step, n=1000 | p50 | p99 | max |
  |---|---|---|---|
  | Native test host | 161 µs | 234 µs | 256 µs |
  | Compiled guest | 5,816 µs | 6,667 µs | 8,044 µs |

  A step is two wakes (window event, then request). The compiled figures include instantiation and the test host's copy of the guest files. They exclude module loading, the runtime's journal and commit, the provider, the model and voice.
- Still open: latency through a provider and real voice; the "has the situation changed?" note trigger; manifest `context.*` budgets; and **live-session reconnect projection** (`coglets/fast-loop/src/attention.rs` pushing bounded heard-only `face.attention_summary` <= 2,048 bytes on `notes`/`presence` change into `FaceCoglet`'s inbox in `coglets/face/src/lib.rs`, which injects it as `urgency: "passive"` via `interaction.inject_context` on `speech.session_open`/reconnect to prevent long-session context bloat or reconnect amnesia).

## Acceptance Criteria

- [x] A model-driven router step's prompt is built only from system prompt,
      presence, notes and the recent window; a test checks its size stays bounded
      over a 2-hour scripted session.
- [x] Writing a note empties the recent window; notes past `notes_max` are
      written to memory before they are dropped.
- [x] Replay of a frozen trace reproduces each step's context exactly (notes are
      recorded outputs, not hidden state).
- [x] Fast steps keep their latency budget while a note is being written
      (scripted voice timeline, p99 reported; test host and compiled guest, no
      provider or voice).
- [ ] Router pushes bounded heard-only `face.attention_summary` on `notes`/`presence`
      change to `FaceCoglet`, which injects it passively on `speech.session_open`
      and reconnect (verified via frozen-trace replay).
