# Editable Minecraft strategy skills

A zero-dependency Node >=22 skill pack for a Cogent's AIDE 2 daemon policy. The
scripts compose CraftMax body operations; they do not embed a Minecraft client,
Mineflayer, an LLM, privileged world access, or a new transport. All files,
including MIT provenance, are isolated in this directory.

## Offline verification

From the repository root, with no install or network:

```sh
node --test skills/minecraft/tests/*.test.mjs
```

The deterministic simulator exercises the production runner, schema snapshots,
and the actual executable policy through a spawned, test-only `aide` substitute.
It verifies completion for all seven skills, failure recovery, partial chest
transfers, capability removal, checkpoint-before-dispatch, and no replay after
lost receipts or daemon restarts. This is not a live Paper/client, geometry,
protection-rail or connector qualification.

## AIDE integration contract (read before enabling)

There is deliberately **no hardcoded live connector mapping**. The pinned
`aide-harness` speaks `aide.2`; its CLI names match
`^[a-z][a-z0-9_]{0,63}$`, so `mc.state` and `mc.goto` are CraftMax semantic names,
not usable AIDE CLI names. CraftMax's legacy `surface.act` shim is not a current
AIDE app registration. This pack does not assume the pending connector PR has
landed. The example config contains placeholders, not discovered capabilities.

1. Run `aide registry --app APP_ID` in the target Cogent workspace.
2. Copy [config.example.json](config.example.json) into the policy data directory
   and replace every placeholder from that registration. Choose one explicit app,
   helper body (`h_...`) and authorized owner (`p_...`, not a display name).
3. The connected app must advertise the following **explicit adapter seam**:
   - State sensor: `subscribe.reports: "state"`, and `pull` accepting `{body}`.
     Its value is the exact CraftMax `mc.state` params object:
     `{seq,at,body,data:{pos,hp,inventory,owner,near,scan,entities,task,...}}`.
   - Optional query sensor: `pull` accepting
     `{body,deadline_s,args:{what}}`, returning an ordinary CraftMax terminal
     `mc.query` receipt. The runner asks `inventory`, `nearest_blocks`, `entities`.
     If absent, omit `query`: state already supplies these observations.
   - Each mapped actuator: arguments `{body,deadline_s,args}` exactly as in the
     corresponding CraftMax schema; result `{status,code,note,evidence}` exactly
     as in the result and operation schemas. An acceptance/job-ID response alone
     is not a terminal receipt. A connector that exposes query as an actuator
     instead of a pull sensor requires an explicit adapter change, not a guessed
     call. This seam is tested offline, not claimed to exist in deployed CraftMax.
4. Map only advertised operations. The runner re-reads the connected registration
   immediately before every act, validates both the pinned CraftMax arguments
   and registered arguments, and refuses missing, ambiguous, disconnected or
   unchecked capabilities. The small validator supports the schema keywords used
   by the snapshots; unsupported keywords, external references and recursive
   schemas fail closed. Inline supported registered schemas rather than weakening
   validation. Registration is an availability gate; the body still owns claims,
   reach, inventory, owner/away-work permissions and all protection rails.

Supported translation verbs are `goto`, `follow`, `dig`, `place`, `collect`,
`blueprint`, `fill_area`, `clear_area`, `take`, `store`, `pickup`, `stop`. No
synthetic `logs`, `build_sites`, `craft`, `torch`, `reclaim`, `escape_liquid` or
hidden exploration call is sent. Unsupported options are refused, not dropped.
Namespaced resources and hashed player IDs are preserved, never repaired.

## Run as a daemon policy

The entrypoint is executable and uses only the installed `aide` command. Let the
harness own AIDE credentials and connections; this policy does not read tokens or
open sockets. Register the executable with the harness's `daemon` trigger using
the deployment's normal `policy_run` interface. Its command is:

```sh
/path/to/skills/minecraft/policy.mjs \
  --config /workspace/data/coworld/minecraft-config.json \
  --task /workspace/data/coworld/minecraft-command.json \
  --data /workspace/data/coworld/minecraft-state
```

Use `--once` for one task followed by exit. Paths must refer to the Cogent's
workspace/data directory; the code directory stays read-only while running.

A policy cannot read the user's chat (AIDE's `aide chat` is output-only). The
Cogent reads the conversation and writes a trusted command file atomically, or
calls `skillRequest` itself. For example, a command file contains:

```json
{"id":"wood-001","text":"gather wood 4","requester":"p_REPLACE"}
```

`requester` must be the actual requester supplied by the Cogent, never a name
claimed inside chat text. Phrase dispatch requires an exact owner match. Direct
skill commands are trusted Cogent instructions, for example:

```json
{"id":"shelter-001","skill":"build-shelter","params":{"x":4,"y":64,"z":4}}
```

The daemon subscribes continuously and drains state lines independently of slow
acts, retaining at most one latest reading. Every skill tick uses a fresh state
pull and optional queries, so buffered pre-act observations, gaps and subscription
sequence resets are never mistaken for post-act evidence. A subscription error
stops the policy; it never tight-reconnects. The loop is sequential: one act at a
time. State/query time is not Minecraft daylight; `obs.time` is explicitly `null`.
Yaw, food, collision flags and hostility are not fabricated. `obs.items` sums
occupied stacks; blocks retain absolute positions plus derived relative offsets.
Task parameters are policy-owned, separate from the body's running action ID.

New command IDs supersede a running task only **between** terminal acts; an act
can take up to 60 seconds (CLI bound 75 seconds). To stop following, submit a new
ID with `{"skill":"follow-friend","params":{"stop":true}}`. Superseding a skill
is not itself a world stop; the explicit stop operation must be advertised and
succeed. Status and failures are written with `aide chat`, not per block.

## Skills and deterministic phrase grammar

Each plain ESM `.js` exports `policy(obs,mem)`. Read/edit these workspace files,
compose the shared helpers, run tests, and restart the daemon to load edits. No
generated concatenation or per-block model call is needed. `skill-recall.js`
builds an index from the actual `// phrases:` headers. It accepts only complete,
unambiguous owner commands, optional leading `please`, and supported argument
tails. Questions, quotes, negation, compound commands and unconsumed words do not
act; return `null` to the Cogent for judgement.

- `gather-wood`: `gather wood 4` gains four logs; `gather wood total 12` targets a
  held total. Uses exact observed vanilla log/stem resource IDs, one bounded
  relocation on known navigation/claim failure, and fails on no inventory gain.
- `go-to`: `go to -12,64,8`, `go to p_PLAYER_ID`, `come here`. Integer coordinates
  only; direct parameters support x/z with current y, r=1..8 and timeout=1..60.
  `gentle:true` is refused because CraftMax has no such navigation argument.
- `follow-friend`: `follow me for 90 seconds` splits into <=60-second acts;
  `follow me` continues until superseded/stopped or the configured tick budget.
  A stop task waits for its own confirmed `mc.stop` receipt before completion.
- `unstick`: `get unstuck`, `i am stuck`, `unstick`. At most three deterministic
  cardinal navigation legs; retries known path failures, not raw player inputs
  or an invented yaw. Confirms movement or an arrival receipt.
- `build-shelter`: `build a hut at 4 64 4`, or an unparameterized shelter phrase.
  Default is a 4x4x4 shell (56 blocks); automatic sites require every envelope
  cell to be explicitly observed empty. Otherwise supply an explicit site; the
  body remains authoritative on placement. Direct params allow `blueprint`
  floor/wall/pillar, integer `size`, `block` and complete x/y/z. The envelope must
  fit 96 cells. It gathers missing material but does not craft; a skipped/partial
  blueprint is not reported done. Lighting is explicitly unsupported.
- `scout-stash`: `stash items minecraft:oak_log 4 at 2 64 0` or
  `get it from the chest minecraft:oak_log 4`. Direct params are `mode` stash/fetch,
  `item`, positive `count`, optional `chest:{x,y,z}`. Without coordinates it uses
  the nearest observed chest/barrel/shulker box. Stash defaults to all held copies;
  fetch defaults to one. Partial confirmed counts are accumulated. Missing
  storage fails visibly, with no invented chest crafting or implicit theft bypass.
- `haul`: `haul items minecraft:oak_log 70 from 2 64 0 to 10 64 0`. Direct params
  `source`, `destination`, `item`, `count` compose goto/take/goto/store in <=64-item
  trips. Only actual moved counts count toward delivery; failures report delivered
  and in-transit progress. Transfers are never blindly retried after failure.

## Durable custody and recovery

The data directory is private (0700); checkpoint files are 0600. An exclusive
`policy.lock` prevents two daemons from driving the same directory. Use exactly
one policy owner per body, including across data directories; this pack cannot
arbitrate independent Cogents. Checkpoints are atomic, fsynced replacements:

- `current.json` points to the current task ID.
- `tasks/ID.json` retains the immutable task, memory, last terminal receipt, and status.
  Checkpoints are bound to the configured app, helper body, owner and mappings;
  changing that identity refuses resume. Use separate data directories per world.
  Completed/failed/superseded IDs do not run again. Always use a fresh ID for a
  deliberate retry. Do not delete these records and then reuse their IDs.
- Before an act, `tasks/ID.json` records `in_flight` and its exact intent. Transport
  timeout/closed errors, malformed receipts or interruption become
  `outcome_unknown`; on restart, persisted `in_flight` is treated the same way.
  Even a new task is blocked until reconciliation. An AIDE exit code 0 is not
  enough to claim Minecraft success.

After a crash, first ensure the old daemon **and its aide children** are no
longer running before removing its stale lock. For an unknown outcome, inspect
the checkpoint, pull fresh body state (and inventory/container observations as
needed), and decide what actually happened. Do not mark it done just because a
process exited. Preserve the original evidence; after reconciliation, archive the
unknown task record, replace the command file with a new unique task ID, and
remove `current.json` to release the global hold before restarting. Never blindly resubmit an uncertain transfer or
build. This manual reconciliation is intentional because the frozen CLI seam has
no durable action-ID lookup or idempotency key.

Checkpoints are bounded per task, not automatically garbage-collected: the
Cogent/deployment owner owns retention of retired IDs and world/player-specific
memory. No secrets, raw chat history, or append-only telemetry are recorded.

## Provenance

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the pinned coworld source,
Mindcraft and Voyager MIT attribution, adaptations, and exact AIDE/CraftMax
reference revisions. Contract snapshots are read-only qualification inputs, not a
new CraftMax protocol fork. Production connector/native-body verification remains
separate from this offline skill-pack qualification.
