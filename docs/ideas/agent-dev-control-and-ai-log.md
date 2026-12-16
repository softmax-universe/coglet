---
status: shipped
priority: low
issue: 383
source: danielsig/ArcDirector (mcp/, control/, onLog)
created: 2026-12-04
---

# Agent dev control over a live world, and a queryable AI log

- **Tracking issue:** [#383](https://github.com/softmax-universe/coglet/issues/383)
- **Reference:** [danielsig/ArcDirector](https://github.com/danielsig/ArcDirector) at [`fb97490`](https://github.com/danielsig/ArcDirector/tree/fb974903bc79e055389d2f460044204aef4cbd6a): [`mcp/src/server.ts`](https://github.com/danielsig/ArcDirector/blob/master/mcp/src/server.ts), [`control/src/protocol.ts`](https://github.com/danielsig/ArcDirector/blob/master/control/src/protocol.ts). Related: Coglet Console (`tools/console/`), [situational slug and blind-first judge](situational-slug-and-blind-first-judge.md) (#333).

## Problem / Motivation

When a coding agent changes a coglet, it can run tests and replay journals, but it can't **drive a live session** to reproduce a bug or check a fix. It also can't ask "why did the assistant do that?" without reading raw journals. ArcDirector ships both:

- an MCP server that joins a running game through a local WebSocket hub;
- an AI log that records every prompt, tool call, reply and System One pick.

## Shipped bounded mock surface

`coglet dev-mcp --fixture PRIVATE_MOCK.json --dev-grant` serves stdio MCP.
The supervisor selects an ABI mock fixture (the `send` object from the existing
ABI `llm` conformance case is a starting point). Without the explicit process-local
dev grant, startup refuses before opening the fixture. This is not a router grant
or a production connection: there is no network/provider/adapter dispatch path.
The four tools are `load { replay?: bool }`, `scrub { steps: N }`,
`force_think {}`, and `read_ai_log { name?, after?, limit?, pattern? }`. `load` resets the selected
world; `load { replay: true }` independently executes and verifies the current
recording before restoring its head. Each forced step stages mock LLM requests
and leaves a `dev.force_think` event in the frozen journal. Every tool attempt
also has a dev-marked process-local control journal entry. EOF ends the session;
there is no background hub.

AI rows reuse `Store::read_ai_log` from #760: exact coglet filter, exclusive
sequence cursor, 1..100 rows and bounded literal metadata pattern, never prompt
or reply bytes. Fields absent from the frozen ABI remain null, not inferred.
The public-event query from #766 is complementary; it cannot query private AI
inputs and is not forked here. Limits: 16 MiB fixture/archive, 32 forced steps,
128 tool attempts, 64 KiB MCP frame and 4 KiB tool arguments.

Named acceptance: `cargo test --locked -p coglet-cli --test dev_surface`,
particularly `agent_reproduces_mock_stuck_case_using_only_three_mcp_tools_and_replay_rows_equal`
and `refuses_without_dev_grant_and_never_infers_it_from_fixture`. The stuck
case is explicitly a scripted mock with pending requests and no world progress,
not a claim of native Wasm execution or a deployed user incident.

### Verified local committed prefixes

`scrub {"steps": N}` retains exactly the first N committed dev steps of the
current recording (0 resets to the supervisor's original fixture; the current
length is also valid). N must be an integer in 0..current length; extra fields
are refused. The session independently replays that prefix from the original
fixture, then executes the same mock program again to reconstruct an actual
resumable runtime, checking replay hashes and records before atomic adoption.
Failures leave the current runtime and AI rows untouched; the separate control
journal still records the attempt. The next `force_think` branches at N, with
no future records, pending requests or AI rows retained. Existing limits and
the mandatory supervisor grant still apply; scrub does not refund tool calls.

Example, after starting the command above with an explicitly supplied local
mock fixture, send these line-delimited MCP requests over stdin:

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"load","arguments":{}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"force_think","arguments":{}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"force_think","arguments":{}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"scrub","arguments":{"steps":1}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"force_think","arguments":{}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"read_ai_log","arguments":{}}}
```

The branch's forced step is 1 and the log contains exactly two metadata rows.
Named acceptance in the same `dev_surface` target:
`scrub_to_zero_and_middle_reconstruct_exact_recorded_heads`,
`scrub_then_force_think_branches_from_selected_prefix_without_future_rows`,
`scrub_failure_preserves_current_head`,
`scrub_rejects_negative_fractional_out_of_range_and_unknown_arguments`, and
`scrubbed_branch_replay_ai_metadata_rows_equal`.

### Private cross-process recordings

The supervisor may add `--checkpoint-out PRIVATE_RECORDING.json` to publish a
checkpoint after each successful `load`, `scrub`, or committed `force_think`.
Publication uses an owner-only temporary file and atomic same-directory rename;
verification, size or write failures preserve the previous recording and session
head. A scrub publishes only the selected prefix, never the discarded future.
EOF needs no extra save command. No checkpoint is written for an unloaded session.

Start another process with the same `--fixture`, `--dev-grant`, and
`--resume PRIVATE_RECORDING.json`. Resume compares the complete parsed fixture
(including private mock inputs), independently replays every committed record,
and reconstructs a resumable runtime before adoption. It refuses malformed,
nonprivate, oversized, noncommitted, altered or mismatched recordings. This is a
local recording format, not a frozen trace/wire contract or a signed archive;
a SHA-256 checksum detects edits, and replay verifies consistency against the
supervisor's fixture, not the provenance of
another local writer. Paths are supervisor CLI options only, never MCP arguments.
Checkpoints contain private fixture and record bytes; do not publish them as AI
metadata. Both checkpoint and trace remain bounded to 16 MiB and 32 steps; the
128-call control journal is process-local and not restored. Reusing the resume
path as `--checkpoint-out` continues publication; omitting output is read-only.

Named acceptance: `cargo test --locked -p coglet-cli --test dev_checkpoint`,
including `checkpoint_survives_eof_and_resumes_in_new_process` and
`resumed_force_think_matches_uninterrupted_recording` (real subprocesses).

The bounded mock slice is shipped. The broader source idea remains open:
multi-client Console hub, arbitrary world snapshots, production scrubbing,
actions/config, teleport/kill and typed reason/plan/spend fields are not shipped.
This adds no snapshot writer, production attachment or runtime API.

## Original Proposed Design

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

- [x] An agent reproduces a recorded "stuck" case on the mock adapter using only the MCP tools: load, `force_think`, `read_ai_log`.
- [x] `read_ai_log` output for a replayed run equals the live run's, row for row.
- [x] The dev surface refuses a session without the dev grant (test).
