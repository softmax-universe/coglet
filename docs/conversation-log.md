# Conversation log

The Softmax app's hub can write one JSON line for every request made to
Babybear, so that a person or an agent can see why a request went wrong. It is
off until you name a folder.

## Turn it on or off

Write the folder's absolute path into `conversation-log-dir` in the hub's own
folder. The hub reads it at the start of every request, so nothing restarts:

```sh
echo "$HOME/softmax-logs" > "$HOME/Library/Application Support/Softmax/hub/conversation-log-dir"
```

Delete that file to turn the log off. The hub creates the folder with access for
you alone, starts a new `softmax-YYYY-MM-DD.jsonl` each day and never sends the
files anywhere (see below for the separate, content-free summaries). While it runs with the log on, it deletes a day's file before any
entry in it is 30 days old. It looks only in the folder named now, so if you turn
the log off or name another folder, delete the old files yourself.

A slow or failing disk never delays a request. Entries are lost instead, and the
hub says so on its error output. A request that is running when Softmax is closed
is logged as far as it got. One that is running when the hub crashes is lost.

## Send turn summaries to your cogent

Separately from the files, the hub sends a bounded, content-free summary of each
finished request to your own cogent's optimizer (`cogent-opt`) on Cogora whenever
`app_presence.cogent` is configured. Set `"stream_turn_logs": false` beside
`cloudflared` in `app_presence.cogent` to turn it off. It needs no log folder.

A summary says where the request went, how it ended, how long it and its
preparation took, the hub's version, and at most 64 tool calls with their time.
Where it went is `computer`, a first-party domain (`minecraft`, `mindustry`,
`chrome`, `browser`, `primer`, `mindister`, `athena` or `babybear`), `domain` for
any other domain, or `none`. Domain names, tool names and error codes come from
fixed lists; any other tool or error is sent as `other` or `tool_error`. No text
of yours, address, path, argument, result or error message is sent.

Sending uses the sign-in that `cloudflared` keeps and never delays a request or
the local file. A summary that cannot be sent is dropped, and the hub says so on
its error output. After a failure other than a missing sign-in, it drops
summaries for a minute.

## What a line holds

| Field | Meaning |
|---|---|
| `at`, `ms`, `turn` | When the request began, how long it took, its ID |
| `source`, `heard`, `text` | Voice or text, the words received, and the words that were acted on |
| `route`, `app_in_front` | Which part answered, and the app that was in front |
| `outcome` | `done`, `failed`, `cancelled` (stopped, or Softmax was closed), `timed_out`, `no_route`, `too_many_turns`, `stale`, `interrupted` (still running when the hub stopped) or `not_finished` |
| `reply`, `error`, `planner_error` | What it said, or why it could not |
| `cogent_told` | `false` if the conversation is shared with the person's cogent, but this turn was kept from it. Otherwise it is missing, which doesn't prove that the cogent heard the turn |
| `steps` | In order: `clean` (spoken requests to an app with a coglet of its own: how long transcript cleaning took, whether it changed the words, and `fallback` if it gave no usable answer in time), `context` (what the model was offered), `model` (one per model call, with tokens and time), `tool` (arguments and the result the model saw), `tool_failed`, `model_refused` and `look_first` (a reply that asked which page was meant, sent back to the model). A task done by the coglets in Chrome adds a `chrome` step for each operation and a `chrome_model` step for each model reply, with the time that each took, before the `tool` step for the whole task, and `chrome_failed` if it ended without an answer |

A field keeps at most 16 KiB and a line about 2 MiB; `steps_dropped` counts the
rest.

## Steps of other domains

A registered domain other than `computer` may report its own steps while it
answers a `conversation_turn`, beside its `speech`, `mood` and `done` frames:

```json
{"kind":"step","id":"<the turn's id>","tool":"mine_block","error":"invalid_plan","took_ms":1200}
```

`tool` is a code of 1 to 64 bytes from `a-z`, `0-9`, `_` and `.`. `error`, a code of
the same shape, and `took_ms`, a non-negative integer, are optional. Other fields are
ignored, and a frame of any other shape is dropped without ending the turn. Each is
logged as a `tool` step with `result.error`, and the summary above sends a name that is
not on its lists as `other` or `tool_error`.

The first 64 step frames of a turn don't count against its 64 reply frames. Later ones
do, and are not logged. Send each step as it happens: the hub holds at most 32 unread
frames and disconnects a domain that sends more at once. A hub without this frame
fails a turn that sends one.

## What stays out

- Values of fields named like a password, token, cookie or key, and anything
  shaped like one in text. This is pattern matching, not a guarantee: a secret
  said or shown in an unusual form can still be logged.
- Visited pages, cookies, calendar events, and what connected accounts hold. From the first time a request reads them, their
  arguments and results, and what the model says after, are kept as sizes only.
  A later request that repeats them is logged as usual.
- `attention` and `clicks`, which say what the person was looking at. Only field
  names and sizes are kept. `front_tab` adds whether Chrome was in front and whether
  its tab could be seen, without the site.

Page text and window titles that the model read are logged, because most failures cannot be
explained without it.

## Read it

```sh
jq -c 'select(.outcome != "done") | {at, text, outcome, error, planner_error}' softmax-*.jsonl
jq -c '{at, text, reply, tools: [.steps[] | select(.step == "tool") | .tool]}' softmax-*.jsonl
```

A request marked `done` can still be wrong, so compare `text` with `reply`, and
`reply` with what the tools returned.

## Local timing contract

This local JSONL format is documented here, not a frozen wire/codegen contract.
Timing additions do not export the log or change its privacy/retention rules.
`at_ms` is a monotonic offset from the turn's start. For `chrome_model` it is
**producer completion**, including failed calls, not the later channel drain.
`took_ms` is elapsed model-call time. Thus its interval is
`[max(0, at_ms - took_ms), at_ms]`. Steps remain in receipt order; completion
offsets need not be sorted. No wall-clock subtraction is needed.

Numeric-only phase steps use the same `at_ms`/`took_ms` fields:

- `turn_custody`: attention admission and acquisition of the domain's turn lock.
- `context_fetch`: optional screen-facts fetch, from worker start to completion.
- `catch_up`: optional cogent catch-up, from blocking-worker start to completion;
  this can finish after the caller stopped waiting. Absent when not configured.
- `preparation_wait`: the caller's wait for context and remaining catch-up budget,
  after custody/history/cleaning. This is not their summed worker time.
- `graph_ready`: waiting to join graph warm-up (not total background warm-up CPU).

Context and catch-up start alongside custody. Both waits use their remaining
budget measured from the same request preparation start; context does not get
another full budget after custody. These observations overlap, so never sum
them for attribution. Clip intervals to the analysis window (e.g. before first
action), sort by start, merge overlaps, and subtract the union once. Worker
completion alone does not show the caller was blocked that whole time. Missing
steps, truncated logs and unfinished workers remain unknown, not zero time.

Consumer coordination: merge the producer change before interpreting new
observations. Lines with numeric `timing_version: 1` have producer-time model
intervals and the phase definitions above. Existing readers of
`chrome_model.at_ms`/`took_ms` need no field rename; lines without this marker
retain drain-time uncertainty and cannot be repaired.
For chromelet `LogSummary.test.js`, add delayed-drain, out-of-order completion,
overlap/clip and missing-phase fixtures using numbers only. Do not count
`preparation_wait` plus its component worker intervals twice, or classify
`graph_ready` as a model call. No consumer change is made in this repository.
Never copy request, page or reply text into reports or public fixtures.
