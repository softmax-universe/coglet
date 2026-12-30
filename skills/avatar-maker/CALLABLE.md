# Callable avatar maker

`maker.py` is a local, zero-dependency Python 3.12 MCP stdio server and trusted
host library. A Cogent can call `avatar_make`, `avatar_edit`, `avatar_preview`
and `avatar_current`. It reuses the [v1 pack checker](../../spec/avatar-pack.md)
and bundled geometry. No paid model, network, upload, code evaluation, renderer
installation or permission change occurs. This is executable authoring, not just
recalled instructions. Register this server explicitly in a trusted host's MCP
configuration; adding these files does not change a running Cogent's tools.

## Invocation and trust boundary

The trusted supervisor supplies a private directory and an authenticated opaque
owner binding, neither taken from model arguments. Use one bound server per
owner. A shared local store is supported with owner-filtered queries, but this
is **not** hostile-process OS isolation: do not share a Unix account or a
writable parent with an untrusted process. Provision a new directory under a
private trusted parent; it must be mode 0700, the database 0600. No upload or
user-supplied pack paths are admitted. Do not connect this process to public
HTTP or expose its command-line controls as general model shell access.

Example host configuration (replace placeholders locally; never commit real
store locations or owner bindings):

```json
{
  "command": "python3",
  "args": ["-B", "skills/avatar-maker/maker.py", "--store", "<private-store>", "--owner", "<bound-owner>"]
}
```

The process speaks newline-delimited MCP JSON-RPC (`initialize`, `ping`,
`tools/list`, `tools/call`). Owner and store are startup configuration only.
Responses contain private candidate handles, choices, palette swatches, outfit
geometry and behavior samples, never store locations or owner identity. Keep
responses in the owner's conversation, not public logs or telemetry.

## Conversation

Ask the Cogent to call these tools in order (ordinary MCP `tools/call`):

```json
{"name":"avatar_make","arguments":{"brief":"make main #557e90"}}
```

This returns three alternatives using Biscuit, Pebble and Bramble. The
previews are **data samplers**, not native screenshots: inspect color swatches,
rigid accessory triangles/fits and timed behavior keys. They cost $0 service
spend, excluding local compute. No active choice changes.

```json
{"name":"avatar_edit","arguments":{"candidate":"<candidate>","brief":"wear pocket"}}
{"name":"avatar_edit","arguments":{"candidate":"<revised-candidate>","brief":"nod gently"}}
```

Each edit creates a new immutable candidate; earlier ones remain available.
Supported phrases are `make ROLE #RRGGBB`, `change ROLE #RRGGBB`, `use biscuit`,
`use pebble`, `use bramble`, `wear none`, `wear neckerchief`, `wear pocket`,
`use outfit ...`, `nod gently`, `nod more`, and `stay still`. Unknown prose is
refused, not guessed or sent to a provider. The Cogent can translate richer
conversational requests into closed data edits:

```json
{"name":"avatar_edit","arguments":{"candidate":"<candidate>","changes":{"colors":{"id":"warm","roles":{"main":"#997755"}},"choice":{"colors":"warm"}}}}
```

`changes` accepts `choice` plus complete single `colors`, `style`, `behavior`,
or `outfit` entries with the existing pack schema. Behavior/outfit catalog
entries are plural in the pack but singular in the edit request. Nothing
accepts a filename, expression, shader, URL, provider or arbitrary script.
A whole part replacement preserves the other catalogs; choice changes are
explicit. New geometry is not generated: the three bundled BEA1 files are
copied unchanged. Every candidate is validated against trusted geometry before
retention. Maximum 24 drafts and 128 selection revisions per owner; quotas fail
closed, never silently evict private work. This bounded initial authoring store
has no deletion or automatic reset API.

## Explicit selection and undo

**Selection is intentionally not a model tool.** After showing the exact
candidate and current revision to the person, the trusted host's person-facing
control invokes `Maker.select(candidate, expected_revision)`. Neither recalled
text, tool output, a model's own assertion of consent nor a brief containing
“apply” counts as selection. MCP has no route to select/undo/export. A local
person can instead use the separate CLI controls:

```sh
python3 -B skills/avatar-maker/maker.py --store '<private-store>' --owner '<bound-owner>' --select '<candidate>' --expected-revision 0
python3 -B skills/avatar-maker/maker.py --store '<private-store>' --owner '<bound-owner>' --undo --expected-revision 1
python3 -B skills/avatar-maker/maker.py --store '<private-store>' --owner '<bound-owner>' --export '<new-private-pack-directory>'
```

The CLI assumes the invoking host/person is trusted; do not hand these flags to
an autonomous shell tool. Selection commits the **authoring choice**, not a
native app preference. The original choice is retained, and undo appends the
preceding selection (or no selection initially). Undoing an undo restores the
selection it replaced. A stale revision is refused atomically across processes.
Restart preserves choices. Export refuses an existing destination and writes
only validated `pack.json` and fixed bundled meshes in a new private directory.
Export is local packaging, never public distribution or renderer admission.

## Private conversation adapter

[CONVERSATION.md](CONVERSATION.md) describes the owner-bound host adapter,
compact visual cards, runnable request/render/revision/selection/undo proof and
remaining production-host wiring. These are private authoring previews, not
native renderer installation. The MCP data-sampler interface above is unchanged.

## Verification and next adapter

```sh
python3 -B -m unittest discover -s skills/avatar-maker -v
ruff check skills/avatar-maker
```

Tests drive actual MCP messages through make/edit/read, explicit host selection,
validated export, undo/restart, stale selection, malformed input, quotas and
two owners sharing a store. Existing hostile pack and all-ten-bear tests remain.
No native fit, animation/clipping, sync, UI rendering or installed Cogent
integration is claimed by these deterministic local tests.

Next slice recommendation: a separately permissioned geometry/export adapter
with a pinned rig profile, fixed provider/local tool allowlist, quoted cost and
attempt budget, immutable outputs and this validator before private preview.
Do not send requests to a generator under this capability. A native renderer
consumer is also separate: it must expand color roles, handle rigid accessory
fits/reduced motion, preserve fallbacks, and require explicit selection before
changing the active face. No grants, new body profile or native upload admission
are introduced here.
