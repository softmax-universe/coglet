---
status: idea
priority: low
issue: 383
source: danielsig/ArcDirector (mcp/, control/, onLog)
created: 2026-12-04
---

# Agent dev control over a live world, and a queryable AI log

- **Tracking issue:** [#383](https://github.com/softmax-universe/coglet/issues/383)
- **Reference:** [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) at [`fb97490`](https://github.com/danielsig/ArcDirector/tree/fb974903bc79e055389d2f460044204aef4cbd6a): [`mcp/src/server.ts`](https://github.com/danielsig/ArcDirector/blob/master/mcp/src/server.ts), [`control/src/protocol.ts`](https://github.com/danielsig/ArcDirector/blob/master/control/src/protocol.ts). Every idea considered is in the [CraftMax ArcDirector catalog](https://github.com/softmax-universe/craftmax/blob/main/docs/ideas/arcdirector-catalog.md). Related: Coglet Console (`tools/console/`), [situational slug and blind-first judge](situational-slug-and-blind-first-judge.md) (#333).

## Problem / Motivation

When a coding agent changes a coglet, it can run tests and replay journals, but it can't **drive a live session** to reproduce a bug or check a fix. It also can't ask "why did the golem do that?" without reading raw journals. ArcDirector ships both:

- an MCP server that joins a running game through a local WebSocket hub;
- an AI log that records every prompt, tool call, reply and System One pick.

## Proposed Design

1. **A dev MCP surface for the Console** that talks to a local or dev runtime, never production. Its tools, modelled on ArcDirector's:

   | Tool | What it does |
   | --- | --- |
   | `list_sessions` | List the running sessions |
   | `list_coglets` | List coglets, with their state summaries |
   | `run_action` | Stage an action as if the coglet had |
   | `force_think` | Stage a plan request now |
   | `set_config` | Change a coglet's config |
   | `save` / `load` | Save or load a world or session snapshot |
   | `scrub` | Fork the journal from step N |
   | `teleport`, `kill` | Mock-adapter utilities |

   Every call is a journal entry marked `dev`.
2. **A queryable AI log.** One row per model or decision call, with:
   - sequence number and coglet;
   - reason and `why`;
   - request (by reference), reply, parsed plan, repairs, tool calls;
   - latency and spend.

   `read_ai_log { name?, after?, limit?, pattern? }` filters it, with the same filter semantics as ArcDirector's `filterAiLog`. The rows come from the journal, so they're the same on replay.
3. **One hub, many clients.** The first MCP process hosts the local hub and later ones join it. After losing the hub, a process retries after a fixed delay. Commands time out instead of hanging.

## What Not to Take / Non-Goals

- Browser-game specifics (camera, render stats).
- Any path to a production session. The dev surface needs a dev grant and refuses otherwise.

## Acceptance Criteria

- [ ] An agent reproduces a recorded "stuck" case on the mock adapter using only the MCP tools: load, `force_think`, `read_ai_log`.
- [ ] `read_ai_log` output for a replayed run equals the live run's, row for row.
- [ ] The dev surface refuses a session without the dev grant (test).
