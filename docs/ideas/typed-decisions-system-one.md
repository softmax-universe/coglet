---
status: in-progress
priority: high
issue: 349
source: TypeSafe Jev; softmax-universe/softmax (packages/jev)
created: 2026-12-03
---

# Typed Decisions (`decide.ask`) Backed by System One Models (TypeSafe Jev)

- **Tracking issue:** [#349](https://github.com/softmax-universe/coglet/issues/349)
- **Reference:** TypeSafe AI, [Introducing System One Models & Jev](https://typesafe.ai/blog/introducing-system-one-models-and-jev),
  [docs](https://docs.typesafe.ai/introduction) (primitives, confidence, patterns);
  Softmax's own Jev game players in `softmax-universe/softmax` `packages/jev/`.

## Problem / Motivation

Most decisions inside a cogent are small, frequent judgments, not prose:

- Face: which app is this utterance for? Is it a barge-in or a backchannel?
- Router (fast loop and attention): should this event interrupt? Is this coglet
  stuck? Should presence change? Is it time to write an attention note?
- Optimizer: does this patch's trace look like a regression? Which ticket first?
- Any coglet: is this action dangerous? Which of these legal moves is best?

Today each of these is either hand-written Wasm logic (brittle) or an
`llm.complete` call that generates text which the coglet then parses
(1–300 s, costly, can return something that does not parse, no calibrated
confidence). Neither fits a step that must finish in tens of milliseconds and
replay exactly.

## Reference: Jev, a System One model

Jev (TypeSafe AI, Sep 2026) is a hosted model that **does not generate text**.
A request is a **state** (text, JSON or images) plus named **typed questions**;
the response is typed answers with calibrated probabilities:

| Primitive | Asks | Returns |
|---|---|---|
| Choice | Pick one option from a list (up to 255) | `choice`, `probabilities`, `confidence` |
| Score | Rate the state on ordered levels | `score`, distribution, `confidence` |
| Noul | Is this statement true? | `noul` probability 0–1 |
| Box | Where is it in this image? | `box` edges, `confidence` |

- All questions in one request are evaluated **in parallel and in isolation**
  against the same state: more questions barely change latency, and there is
  no context rot between them.
- Reported end-to-end latency 70–500 ms; input $0.042/MTok, output free.
- Answers can never be type errors; the answer space is defined by the caller.
- Trained with RL for calibrated decisions, so `confidence` is usable for
  routing: act when sure, escalate to a reasoning model or a human when not
  ("System 1 vs System 2").
- Design guidance: ask **atomic** gut-check questions and combine them in code
  (composite scoring), screen with a cheap Noul first, route by confidence or
  probability, speculative fan-out.

Softmax already uses Jev to play Coworld games (`packages/jev`): the player
builds a **menu of complete legal actions** from its private seat observation,
asks Jev a Choice question to rank them, validates the candidate set and
distribution, and sends the chosen action on the ordinary player socket. The
game keeps validation, fallback and replay. A provider-neutral sidecar
(`COWORLD_LLM_ENDPOINT`) lets other System One models (e.g. Liquid D1) answer
the same schema.

## Why it fits coglets unusually well

A coglet step must be short, metered, deterministic on replay, and stage
typed actions. A System One call is exactly that shape:

- **No parsing step.** The answer is already a typed value the Wasm policy
  can branch on, so the policy stays small and the step cannot fail on a
  malformed reply.
- **Replay is trivial.** The recorded answer (choice, probabilities,
  confidence) is a small CBOR value in the journal; replay never calls the
  model, the same as `llm.complete` replies today.
- **Latency fits the fast loop.** 70–500 ms per call, with many questions in
  one call, is inside Face and router budgets where a text LLM is not.
- **Confidence gives a natural escalation rule** that matches presence and the
  System 1 / System 2 split already in the design: the router answers fast
  when confident and hands the case to an LLM coglet, the optimizer or the user
  when not.

## Proposed Design

### 1. A `decide.ask` capability

An adapter capability next to `llm.complete`, provider-neutral (Jev first, any
System One-compatible model by catalog entry):

```idl
DecideAsk
  model      str                       Catalog id, e.g. "jev-latest", "liquid/d1".
  state      [StatePart]               Text, CBOR/JSON, or image refs (never raw secrets).
  questions  {str: Question}           Named; evaluated in parallel and independently.

Question
  kind          "choice" | "score" | "noul" | "box"
  instructions  str
  options       [str]?                 choice: 2..255 options (ids the coglet owns).
  levels        [str]?                 score: ordered levels.

DecideAnswer                          Per question name.
  kind           as asked
  choice         str?                  One of the offered options, never anything else.
  score          f32?
  noul           f32?                  Probability the statement is true.
  box            Box?
  probabilities  {str: f32}?
  confidence     f32?

DecideResult
  answers  {str: DecideAnswer}
  usage    Usage                       Tokens and spend, charged to the coglet's grant.
```

- The adapter **validates** every answer against the question (choice in the
  offered set, distribution sums to 1) before it reaches the coglet, and
  returns a typed error otherwise. A coglet never sees an out-of-schema value.
- Grants carry `decide.*` budgets (spend per period, allowed models) like
  `llm.*`.
- Recorded like every adapter outcome; replay uses the recorded result.

### 2. Patterns the SDKs provide

Small helpers in the Rust/Python/Go/Swift coglet SDKs, not runtime features:

- **Legal-menu choice** (the `packages/jev` pattern): build complete candidate
  actions, ask one Choice, execute the chosen candidate. The coglet, not the
  model, owns legality; on low confidence or error fall back to a scripted
  baseline.
- **Confidence routing:** `if confidence >= t then act else escalate`, where
  escalation is `llm.complete`, a ticket, or `attention.request`. Thresholds
  live in coglet config so the optimizer can tune them by patch.
- **Composite score:** several atomic Score/Noul questions combined with
  weights in code.
- **Noul screen:** one cheap Noul gate before an expensive call.
- **LLM-authored choice points** (from
  [ArcDirector](https://github.com/danielsig/ArcDirector)'s `choose`, see
  [`src/inference/system-one.ts`](https://github.com/danielsig/ArcDirector/blob/master/arc-director/src/inference/system-one.ts)):
  the slow-path LLM writes a labelled `choose("goal") { a: …; b: …; c: … }`
  into its [plan program](arc-plan-programs.md), and the fast loop asks one
  Choice over the labels **when it reaches that step**, so the decision uses
  the world as it is then.
  - Choices whose first verb isn't ready (on cooldown) are left out of the menu.
  - With repair turns, a reply with fewer than `min_choices` (3) goes back to
    the model, since models left alone write only one or two.
  - An LLM may stand in as the System One backend (greedy decoding, about
    100–200 ms) when no decision model is available.
- **Order-robust scoring for evals:** ask each decision case with the options
  in both orders and score the worse pick (ArcDirector's
  [`src/bench/decision.ts`](https://github.com/danielsig/ArcDirector/blob/master/arc-director/src/bench/decision.ts)).
  This catches position bias before a threshold is tuned.

### 3. First uses in the cogent

| Where | Question(s) | On low confidence |
|---|---|---|
| Face `speech.end` | Choice: which app coglet; Noul: needs confirmation | Ask the user |
| Router event intake | Noul: interrupt now; Choice: present / absent / check-in | Hold for check-in |
| Router presence | Score per coglet: needs attention | Keep current presence |
| Attention notes ([two-timescale context](two-timescale-attention-context.md)) | Noul: situation changed, write a note | Write on step count |
| Guardrail before effectful actions | Noul: destructive / exfiltrating / off-task | Require approval |
| Optimizer | Score: regression risk of a patch trace; Choice: next ticket | LLM review |
| Context compaction ([narrator diary](narrator-diary-and-run-aligned-compaction.md)) | Score per transcript item: keep / truncate / drop | Keep verbatim |
| Game / controller coglets ([DecisionModelCoglet](decision-model-coglet.md)) | Choice over legal action menu | Scripted baseline |

### 4. Learning loop

Every `decide.ask` call records state ref, questions and answer. Outcomes
downstream (user corrected Face, escalation overturned the answer, game result)
are joined in the journal, giving the optimizer a calibration report per
question and a labelled set to distil a question into Wasm logic or tune its
threshold. Recorded calls are the same records the `packages/jev` exporters
produce for training, so game and cogent data share one format.

## Non-goals

- Replacing `llm.complete`. Text, code, plans and speech stay with LLMs;
  `decide.ask` is for judgments code consumes.
- Calling the model from inside a game or a runtime. As in `packages/jev`, the
  model is called by the coglet's policy through its adapter; the game or
  surface keeps validation and fallback.
- Any change to the Wasm ABI. This rides on the generic adapter action path
  proposed in [LLMs on coglets](../cogent-design/llms.md); until then it can
  be served through `llm.complete` with a typed request kind.

## Shipped so far

- `crates/coglet-llm/src/decide.rs` (`DecideAsk` with choice/score/noul/box answers, schema validation, confidence escalation, replay with no adapter calls; `cargo test --locked -p coglet-llm --test decide`), plus SDK helpers (`noul_screen`, `composite_score`, `paired_choice_eval`, `recorded_choice`) and `early_exit.rs`.
- Opt-in Face `speech.end` routing via one Choice, served through `llm.complete` with a `decide.choice` request kind (`cargo test --locked -p coglet-face --test app_routing`; scripted answers, no model).
- Still open: the `decide.ask` capability spec (CDDL + JSON Schema) with golden fixtures under `spec/`, and hosted Jev p50/p99 latency and cost for 1, 5 and 20 questions.

## Acceptance Criteria

- [ ] `decide.ask` capability spec (CDDL + JSON Schema) with golden fixtures for
      all four question kinds, including rejected out-of-schema answers.
- [ ] A mock System One adapter passes the same conformance suite as the Jev
      adapter; replay of a recorded journal reaches the same state hash with no
      adapter calls.
- [x] Face routes `speech.end` to an app coglet via one Choice question, with
      confidence-routed fallback to asking the user (scripted timeline test).
- [ ] Measured p50/p99 latency and cost for 1, 5 and 20 questions per call
      against the hosted Jev API, reported in the PR.
