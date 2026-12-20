# Offline pinned view-session replay

`coglet view-catalog replay` inspects a caller-exported session without installing
an adapter, executing an action, contacting a provider, resolving a schema URI,
or consulting a wall clock. Its report is explicitly offline: supplied snapshots
are historical inputs, not proof of actual execution or current authority.
This is a local file format, not a new adapter wire protocol or a trace exporter.
It does not complete the live-adapter work tracked in issue #651.

```sh
coglet view-catalog build --catalog catalog.json
coglet view-catalog replay --catalog catalog.json --expected-pin sha256:REPLACE \
  --recording session.json --capabilities capabilities.json --grants grants.json \
  --coglet coglet:REPLACE --epoch 1 --logical-time 10
```

Use the canonical document pin printed by `build`. The catalog grammar is exactly
that of `view-catalog build|preview` (see [catalog authoring](view-catalog.md)).
Capabilities and grants are the existing generated JSON snapshot types. Every
flag above is mandatory. No grants, identity, clock or capabilities are inferred
from session metadata or environment variables. One snapshot pair, coglet, epoch
and logical time applies to the whole invocation; export separate recordings to
inspect different snapshot boundaries. Requests retain their original deadlines
and epochs. The explicit epoch must match each admitted request; Bridge rechecks
the supplied grant epoch, expiry, capability schema pins, direction, identity,
readiness and deadlines at every step.

## Exported local recording

The JSON object has only `steps` and `responses` arrays. Unknown fields, malformed
JSON and trailing non-whitespace are errors. For example (hex placeholders below
must be replaced by actual bytes):

```json
{
  "steps": [
    {"kind":"open", "view":"editor", "request":"READ_CBOR_HEX"},
    {"kind":"act", "request":"ACT_CBOR_HEX"},
    {"kind":"index", "page":0}
  ],
  "responses": [
    {"kind":"read", "request":"READ_CBOR_HEX", "response":"READ_REPLY_CBOR_HEX"},
    {"kind":"act", "request":"ACT_CBOR_HEX", "response":"ACTION_OUTCOME_CBOR_HEX"}
  ]
}
```

`request` is hexadecimal of existing generated `Read::to_cbor()` or
`Act::to_cbor()` bytes (canonical CBOR body, not a `{type,body}` wrapper).
`response` is hexadecimal of the existing typed `read-reply` or `action-outcome`
CBOR body, respectively. There is no custom outcome envelope. Read replies bind
the correlation ID; action outcomes bind both action ID and correlation ID.
All response bodies are decoded and validated even if an earlier step will be
refused. A failed read reply is a refused open. A failed action outcome is an
accepted Bridge call but never a successful causal fact. Bridge itself decides
which successful terminal outcomes unlock subsequent views.

`steps` preserves attempted navigation/action order, including refused attempts.
`responses` preserves only adapter-call order: omit responses for attempts Bridge
refuses before dispatch (expired grants, hidden views, etc.). Each admitted call
must match the next response's direction and exact request bytes. Responses are
consumed exactly once. Missing, reordered, mismatched or leftover responses make
the entire recording invalid; they are not merely reportable refusals. A changed
snapshot may thus invalidate a previously successful recording until its exported
response list is adjusted to the newly admitted calls. The tool never retries or
synthesizes responses. An `index` step is a local projection and consumes none.

## Report and bounds

Only after complete input validation and replay does stdout receive one JSON
report: `offline`, explanatory `authority`, `document_pin`, `root`, initial page-0
`index`, and ordered `steps`. Each step has `accepted` and either `result` or
`refusal`. Accepted opens include rendered `view` and unchanged response hex;
accepted actions include response hex; index steps include rendered `index`.
`accepted` describes admission by this offline Bridge, not a real action or a
successful outcome. Repeated invocations with identical inputs produce identical
stdout bytes. Errors go to stderr with nonzero exit and no partial stdout.

Inputs must be regular local files, each at most 1 MiB (four files, at most 4 MiB
cumulative). The recording has at most 128 steps and 128 responses, checked while
parsing without trusting sequence size hints. Each decoded request or response
is at most 4 KiB, checked before hex allocation. Catalog canonical bytes retain
Bridge's 64 KiB bound, with its 128-operation and 4 KiB view bounds. Thus both
replay allocations and accumulated output have finite, input-independent ceilings;
there are no configurable unlimited budgets. Input files are never rewritten.
Schema text and labels remain inert bytes, including URLs or shell-like labels.
Do not place secrets in a recording: reports intentionally include supplied
response bytes. This command does not export or authorize access to live data.
