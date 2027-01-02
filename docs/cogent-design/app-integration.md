# App integration

How an app becomes something a cogent can use. The app's developer exposes one
or more **adapters**; we run **coglets** that drive the app through them. Blender, Chrome,
Editors, Mindustry and phone apps all integrate the same way. Part of the
[cogent design](README.md).

## Where a runtime lives

The same coglet and the same adapter work in all three placements. The choice
is about latency and isolation, per app.

| Placement | How coglet and adapter meet | When |
|---|---|---|
| Inside the app | In the same process | The app is ours, or wants to embed a runtime. |
| On the user's machine | A local link | The app does not host a runtime itself. Another app on the machine that hosts one, such as the Softmax app, runs the coglets for it. |
| On Softmax infrastructure | Over the network | The app is remote, or the coglet runs on a Softmax-hosted runtime. |

An app may have several adapters (one for its UI, one for a player, one for a
game master), and a runtime may be connected to several adapters at once.

## Adapter

The adapter sits between the runtime and the real world: a microphone, a
speaker, an app such as Blender or Chrome, a job scheduler. It holds no coglet logic. An
adapter is built by the app's developer and exposes only what they choose, in
the way a web API or an MCP server does. It speaks the messages below to one runtime over a private local link. How that
link is carried (a separate process, or the runtime embedded in the app) is a
deployment detail and changes none of the messages. `Hello` (version
negotiation), `Capabilities` (advertised typed operations), and SHA-256-pinned
extension catalogs (`spec/catalogs/`) form the **negotiation meta-protocol** —
like MIME types, they standardize how endpoints specify and agree on IO/schema
profiles (`spec/capabilities/speech.md`, `screen-overlay.md`, etc.) without
hard-coding a single closed format.

### `AdapterApi`

What the runtime may ask of an adapter.

```idl
AdapterApi
  observe(Read) -> ReadReply
      Return one bounded snapshot of something in the app. No side effects.
  act(Act) -> Accept
      Admit or reject one action. If accepted, the adapter later sends exactly one Event of kind
      `action.outcome` carrying an Outcome.
```

### `RuntimeApi`

What an adapter sends to its runtime.

```idl
RuntimeApi
  hello(Hello) -> HelloReply
      Open the session and agree a protocol version. Always first.
  capabilities(Capabilities)
      Advertise everything this adapter can do. A full replacement.
  grants(Grants)
      Say which coglet may use which operation. A full replacement.
  event(Event)
      Report something that happened. `source` is this adapter.
  health(Health)
      Heartbeat, sent by both sides at least once a second.
  kill(Kill)
      Announce that the off-switch was already pulled. Not a request.
```

### Session types

```idl
Hello
  adapter         AdapterId
  offer           VersionOffer  `{versions: ["0.1"]}`.
  clock           u64           The adapter's clock now, so deadlines can be mapped onto it.
  correlation_id  Id

HelloReply
  selection       VersionSelection  `{version: "0.1"}`.
  correlation_id  Id

Capabilities
  revision        u64         Starts at 1 and rises with every replacement.
  clock           u64
  entries         [CapEntry]
  correlation_id  Id

CapEntry
  # One group of related operations, for example `speech.control`.
  name       OpName
  events     [OpName]       Event kinds the adapter may send.
  reads      [OpName]
  actions    [OpName]       Operations a coglet may `emit`.
  exclusive  [OpName]       Resources only one coglet may own, for example `audio.speaker`.
  schemas    {OpName: str}  A pinned schema URI for every name above.

Grants
  epoch           u64      Rises with every replacement. Requests carrying an old epoch are
                           denied.
  entries         [Grant]
  correlation_id  Id

Grant
  coglet      CogletId
  operations  [OpName]  Operations this coglet may use.
  resources   [OpName]  Exclusive resources this coglet owns.
  expires     u64       Adapter-clock time at which the grant lapses.

Health
  state           "ready" | "degraded" | "stopped"
  clock           u64
  pending         u64                             Admitted actions that have no outcome yet.
  correlation_id  Id

Kill
  reason          str
  correlation_id  Id
```

### Request types

```idl
Act
  grant_epoch  u64     The grants epoch the runtime believes is current.
  action       Action

Read
  coglet          CogletId
  capability      OpName
  args            ProfileMap
  grant_epoch     u64
  deadline        u64
  correlation_id  Id

ReadReply
  correlation_id  Id
  ok              bool
  value           ProfileMap?
  snapshot        u64?         A revision number for the snapshot. Present when ok.
  error           Error?
```

### Adapter duties

- Validate identity, epoch, operation, resources, arguments and deadline before accepting.
- Send exactly one outcome for each accepted action, and none for a rejected one.
- Reject any deadline more than 60 seconds ahead.
- Treat a repeated `(coglet, id)` as a retry: return the stored answer, never run it twice.
- Stop all output and revoke all grants on kill or disconnect.

### Several adapters on one runtime

A runtime may hold sessions with several adapters at once, for example one for
audio and one for a display.

- Each adapter has its own session, its own grants and its own off-switch.
- An operation name belongs to exactly one adapter, so the runtime always knows
  where an action goes. Two adapters advertising the same name is an error.
- A coglet's manifest can draw on operations from any of them.

The spec describes a single session and does not yet say how several coexist,
so this still needs to be written down.

## Local companion discovery over `domains.sock`

The app-presence bridge also accepts companion registrations on the private,
same-user `domains.sock` (u32 big-endian length followed by UTF-8 JSON; maximum
frame size 1 MiB). This local protocol is distinct from the adapter session
protocol above. Existing registrations remain valid with all indices omitted.

```json
{
  "kind": "register",
  "domain": "editor",
  "device": "<runtime public key>",
  "match_rules": [{"app_bundle_id": "org.example.editor"}],
  "catalog": [{"name": "document.inspect", "parameters": {"type": "object"}}],
  "docs": [{"id": "guide", "name": "Guide", "summary": "Document model"}],
  "skills": [{"id": "outline", "name": "Outline", "summary": "Starter recipe", "triggers": ["outline"], "version": "1"}]
}
```

Each companion domain may advertise up to 64 capabilities, with unique names
of at most 128 bytes: two or more dot-separated segments, each starting with a
lowercase ASCII letter and otherwise containing lowercase letters, digits or
underscores. Each entry must have `parameters.type == "object"`. The serialized
catalog is limited to 64 KiB. `docs.read` and `skills.read` are reserved for
reference fetches, not advertised tools. The `computer` domain retains its
existing `CAPABILITIES` plus internal Chrome press allowlist and count limit;
companion tools never enter `Bridge::catalog()` or enable computer account reads.

`docs` and `skills` default to empty arrays. Each is limited to 64 entries and
64 KiB serialized. An `AdapterResource` has required `id`, `name`, `summary`,
optional `triggers` (default empty), `version`, and `sha256`. IDs are unique
within each index, 1–128 ASCII alphanumeric/period/underscore/hyphen bytes (not
paths). Name and summary are nonempty, control-free UTF-8 strings of at most
128 and 512 bytes. At most 16 nonempty, control-free triggers of 128 bytes each
are allowed. Optional versions are 1–64 control-free bytes; SHA-256 metadata is
64 lowercase hexadecimal characters, an adapter assertion, not an authenticity
proof. Unknown manifest fields, including inline bodies, are rejected.

### App Bridges (`planner: true`)

A registration with `"planner": true` (default `false`) is an App Bridge for
other software, such as an editor adapter or a headless MCP server. It gets no
`conversation_turn`. While its app is in front, the runtime's planner serves the
turn, with the same history, screen facts and time limit as on the desktop.
Every planner turn, in front or not, may call the tools of all connected bridges
and read their skills with `read_skill("<domain>/<id>")`.

- `match_rules` may be empty: such a bridge is never in front.
- The domain starts with a letter and must not take the first part of a Computer
  capability's name, nor `computer`, `chrome`, `app`, `docs` or `skills`.
- Each tool name starts with the domain, `-` written as `_`, and a dot, and is
  at most 64 bytes. Each catalog entry is at most 8 KiB.
- One turn offers at most 64 bridge tools, by domain order, and fewer if the
  model provider's limit leaves less room.
- A call is `tool_call` with `turn_id` and `expires_at`; answer it with one
  `tool_result` of at most 64 KiB. `{"kind":"cancel","turn_id":…}` ends it.
- A bridge's results count as private words written by someone else, whatever
  they hold, an error included: the planner sees each under `untrusted_result`.
  The turn may still call bridge tools and read skills, but no longer reaches the
  web or controls the Mac, the log keeps only sizes, and Cogora is not told.

App-presence and planner integrations use the public `Bridge::domain_catalog`,
`domain_docs`, and `domain_skills` queries for exactly one connected domain.
Disconnected domains return an error, while connected empty indices return empty
arrays. The bridge removes all advertisements on disconnect; there is no global
merged catalog or automatic injection of these indices into a planner prompt.

Read full references only when needed in the selected app. Use
`Bridge::read_resource(domain, "docs.read" | "skills.read", id)`, or the equivalent
multiplexed `Bridge::request(domain, frame)`:

```json
{"kind":"tool_call","capability":"docs.read","arguments":{"id":"guide"}}
```

The bridge supplies the correlation `id` at the top level. The adapter responds
once, copying that correlation ID (not the resource ID):

```json
{"kind":"tool_result","id":"<correlation>","result":{"body":"Reference text"}}
```

`skills.read` has the same shape. A failed read may return a result object with
an `error` instead of `body`. Only an ID advertised in that domain's corresponding
index may be read, and arguments must contain only `id`. Replies are limited to
256 KiB serialized, with an object `result` and `kind: "tool_result"`. Sending is
bounded to 5 seconds, and resource replies have a 10-second deadline measured
from request creation (also enforced by `Reply::next_within`). Dropping a reply
removes its pending correlation. These calls must be read-only: no execution,
installation, writes, or automatic retries.

Adapter documents and skills are **untrusted, domain-scoped reference/starter
packages**, not root system instructions or grants. Consumers must keep their
provenance and domain when loading them, never treat embedded instructions as
policy, and never overwrite cogent-owned learned skills or policies. Fetching a
recipe does not execute it or authorize any of its actions. This bridge only
returns data: it has no skill-install or policy-update path. Adapters targeting
older routers must omit the new fields (older registrations reject unknown
fields); no protocol negotiation or permission expansion is implied.

## App coglets

App coglets are the coglets that drive apps: for example `BlenderCoglet`,
`EditorCoglet`, `BrowserCoglet` for Chrome, `MindustryCoglet`, and coglets
for phone apps.

Coglets and apps are many-to-many:

- **Several coglets can drive one app.** An editor might have one coglet
  editing a document and another organizing workspace files, each through a
  different adapter, or both through the same one.
- **One coglet can drive several apps.** A coglet that helps with research
  might use Chrome and a notes app together.

Whichever way they are split, app coglets have the same shape. Each keeps a
skill library and what it has learned in its own memory, takes a `UserIntent`,
and acts through the adapters it has been granted.

### `AppCoglet`

Written for the simplest case, one coglet driving one app, with `<app>`
standing for the app's own name, for example
`blender.act`.

```idl
AppCoglet
  subscribes  <app>.state, <app>.event, <app>.result
  needs       <app>.act, <app>.query, llm.complete, intent.report
  owns        (whatever its adapter makes exclusive)

  provides  intent.request      UserIntent      addressed
            Look in the skill library. If a skill fits, run it through the adapter. If none
            does, report `needs_help`.
  on        <app>.state         AppState
  on        <app>.event         AppEvent
  on        <app>.result        AppResult
  calls     intent.report       IntentReport    addressed
```

### App adapter

A developer can expose whatever they like. As a starting point, this is a
simple shape with five operations that fits most apps. What goes inside them is
up to the app's developer.

```idl
-- events, adapter to coglet

AppState
  revision  u64
  diff      ProfileMap          Changes since the previous revision, limited to what the coglet
                                may see.

AppEvent
  type      str                 Something that happened in the app.
  data      ProfileMap

AppResult
  # The answer to one query.
  query     Id
  ok        bool
  value     ProfileMap?
  cursor    str?                Pass it back for the next page.
  error     Error?

-- actions, coglet to adapter

AppAct
  # `<app>.act`. Changes something in the app. The adapter decides whether it is allowed.
  verb      str                 One of the verbs this adapter offers.
  params    ProfileMap

AppQuery
  # `<app>.query`. The answer arrives as an `<app>.result` event with the same id.
  query     Id
  what      str                 One of the things this adapter can be asked.
  params    ProfileMap
  cursor    str?
  limit     int 1..64
```

A developer who does not want to design verbs can offer one: a verb that runs a
script in the app's own language. That is their choice to make, and the coglet
then carries its skills as scripts.

| App | Adapter is | Verbs it might offer | A coglet that might drive it |
|---|---|---|---|
| Blender | an add-on | `run_script`, or `add_object`, `transform`, `render` | `BlenderCoglet` |
| Chrome / Chromium | a signed MV3 extension + Native Messaging host (`SoftmaxBrowserHost`) over `0600` UDS | `browser.open`, `browser.snapshot`, `browser.extract`, `browser.batch`, `browser.commit` (task tab groups, host-enforced sensitive barrier, toolbar kill switch) | `BrowserCoglet` |
| SaaS & local tools | a generic MCP / Composio bridge (`SoftmaxMCPHost`) over `0600` UDS | `mcp.catalog`, `mcp.call`, `mcp.write_call` (vault-leased secrets, host-pinned tool manifest, mandatory person write confirmation) | `AppCoglet` / domain coglets |
| Unadapted Mac apps | `macos.automation` / `macos.step` fallback | allowlist-only `macos.script` (Shortcuts / pinned AppleScript templates), then individually user-confirmed `macos.step` with instant `Escape` kill switch | `AppCoglet` / `Face` |
| A text editor | an extension | `read_document`, `edit_document`, `list_files` | `EditorCoglet` |
| Mindustry | a game mod | `move`, `mine`, `build`, `research` | `MindustryCoglet` |
| A phone app | built into the app | whatever the developer exposes | one or more |

Concrete contracts for the signed-in Chromium bridge, MCP/Composio adapter,
and supervised macOS fallback hierarchy live in
[spec/capabilities/browser-mcp-macos.md](../../spec/capabilities/browser-mcp-macos.md)
and [ADR-0049](../adr/0049-softmax-mac-companion-adapters.md). Open browser
design work learned from running Loopy, a working MV3 assistant (typed outcomes
for tasks that never act, in-browser steering, hosted placement), is in
[docs/ideas/loopy-browser-agent-lessons.md](../ideas/loopy-browser-agent-lessons.md).

The verbs in this table are examples, not a catalog. An app can also offer more
than one adapter, for example one for a player and one for a game master.
