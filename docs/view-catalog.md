# Offline pinned view catalogs

`coglet view-catalog` authors and previews local presentation data using the
existing `coglet_llm::sfmd_view::Bridge`. It does not install a catalog, create a
grant, contact a provider/adapter, parse Markdown, fetch schema URLs, or execute
`open`/`act`. Existing CLI commands and opt-in behavior are unchanged.

A catalog is a closed JSON object with a `views` array. Every view supplies
`name`, `requires` (an array of prerequisite fact names), and `operations`.
Every operation supplies `name`, `kind` (`read` or `act`), `label`, `schema`, and
`requires`. The schema is a string containing exact UTF-8 schema bytes: whitespace
inside that string changes its pin; the builder never parses or fetches it.

```json
{"views":[{"name":"editor","requires":[],"operations":[
  {"name":"editor.read","kind":"read","label":"Read editor",
   "schema":"{\"type\":\"object\"}","requires":[]},
  {"name":"editor.publish","kind":"act","label":"Publish",
   "schema":"{\"type\":\"object\"}","requires":["editor.prepare"]}
]}]}
```

Build validates the complete catalog and prints JSON containing `document_pin`:

```sh
coglet view-catalog build --catalog catalog.json
```

The pin is SHA-256 over `Bridge::document`'s canonical length-delimited bytes,
not over the input JSON text. View/operation order is retained; prerequisite
sets are sorted. Retain this pin independently for preview. No input is rewritten.

Preview requires every snapshot/selection explicitly (there are no ambient
identity, grant, time or page defaults):

```sh
coglet view-catalog preview --catalog catalog.json \
  --expected-pin sha256:RETAINED_PIN \
  --capabilities capabilities.json --grants grants.json \
  --coglet coglet:1111111111111111111111111111111111111111111111111111111111111111 \
  --epoch 1 --logical-time 10 --page 0
```

Capabilities and grants are ordinary full JSON body snapshots from
[the adapter protocol](../spec/surface-protocol.md), not new wire types.
Capability schema entries must match `sfmd_view::schema_pin` of each operation's
exact schema bytes. Supplied snapshots are local hypothetical inputs, not proof
of live authority. Output JSON contains `document_pin`, the existing constant
Bridge `root`, and exactly one Bridge `index` page. The root describes the
Bridge interface; these descriptions do not add CLI `open` or `act` commands.

The fresh Bridge has no successful-action facts. Views/read operations with
prerequisites remain hidden, as do ungranted, expired, wrong-epoch or
schema-pin-mismatched reads. Actions are not listed by the index. Pagination
uses declared positions (8 views per page), even when views are hidden; an
out-of-range page is an error, not a successful empty page.

Each JSON input is capped at 1 MiB and must parse completely, including its
tail. Bridge additionally enforces its canonical 64 KiB catalog budget, 128
view/operation bounds, 4096-byte schema bound, name/label rules, and bounded
index output. Invalid catalogs, wrong pins and malformed snapshots fail before
any stdout result. Files are read-only; no network, dispatch or authority
mutation is involved.

Acceptance tests:

```sh
cargo test --locked -p coglet-cli --test view_catalog
cargo test --locked -p coglet-llm --test sfmd_view
```
