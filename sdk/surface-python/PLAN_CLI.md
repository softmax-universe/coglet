# Offline planning input compiler

From this SDK directory:

```sh
uv run --locked python -m coglet_surface.plan_cli --template template.json --tail tail.json
uv run --locked python -m coglet_surface.plan_cli --template template.json --tail tail.json --catalog-config catalog.json
```

This command only compiles local inputs. It does not call a provider, read a live
catalog, discover files, use environment grants, dispatch tools, or modify inputs.
It is an opt-in command, not a replacement for runtime authorization, reply
validation, or the gateway. It makes no token, cache-hit, cost, or latency claims.

## Files and output

All operands must name explicit regular UTF-8 JSON files, each at most 4,194,304
bytes. No stdin, URLs, directories, FIFOs, or paths embedded in JSON are consumed.
Symlinks to regular files are accepted. Each file must contain exactly one JSON
object. Duplicate object keys at any depth, unknown configuration fields,
nonfinite numbers, floats, invalid Unicode, and invalid logical times refuse the
whole compilation. Nested observation/reply-schema objects remain caller data,
not configuration, and may have arbitrary keys; the existing portable prompt
subset (including signed 64-bit integers) applies to these values.

Success writes one compact JSON envelope plus newline, with exactly `system` and
`user` string fields, to stdout. These strings are exactly the existing
`StablePrompt.build` or `projected_planning.assemble(...).gateway_input` result.
No local pins, accounting, or diagnostic fields are added. The decoded system
string is byte-stable for a fixed template regardless of tail/catalog changes.
The standing kit is caller-owned: do not put changing schemas into the template.

All parsing, validation and serialization complete before any success bytes are
written. Invalid input exits 2 with no stdout and a fixed stderr diagnostic that
does not echo paths, keys, schemas, observations or exception text. CLI argument
errors likewise use a fixed diagnostic. `--help` is ordinary usage text, not a
compiled envelope. Output transport errors are not input validation failures.

## Template and tail

`template.json` (all four fields required, no extras):

```json
{"identity":"planner","instructions":"Choose tool names.","kit":["observe","request_schema"],"reply_schema":{"type":"object"}}
```

`tail.json` (all four fields required, no extras):

```json
{"observations":{"seen":[]},"events":[],"goals":["plan"],"program":null}
```

Without `--catalog-config`, these pass directly to `StablePrompt` and `PromptTail`.
The combined UTF-8 system/user size is bounded at 4,194,304 bytes (not tokens or
transport JSON overhead).

## Optional catalog configuration

The file explicitly supplies a caller-granted catalog, not a source of authority.
Schema text is an opaque JSON string: it is encoded to UTF-8 without parsing or
reserializing the schema. Whitespace, Unicode and trailing newlines survive
projection/explicit restoration byte-exact. A model observation cannot replace
these pinned bytes.

Required top-level fields: `catalog`, `logical_time`. Optional fields:
`previous_logical_time`, `history`, `request`, `limits`, `max_input_bytes`.

- `catalog` requires `identity` and ordered `tools`.
- Each identity requires exactly `catalog_id`, `revision`, `sha256`.
- Each tool requires `tool_id`, `schema` (string), `schema_sha256`; optional
  `eligible` defaults to true. Catalog and schema SHA-256 pins are validated by
  the existing helper. Tool names must be unique.
- `logical_time`, revisions and all supplied history/invocation times must be
  exact unsigned 64-bit integers, not booleans or floats. Optional
  `previous_logical_time` is null for a first call; otherwise it must not exceed
  `logical_time`. No wall clock or session state is inferred.
- Full history has `identity`, `start`, `through`, `complete`, `invocations`.
  Invocations require `tool_id` and `logical_time`, in nondecreasing order within
  the window. `through` must equal `logical_time`. Missing history or any missing
  history field conservatively means incomplete, even if `complete` is true.
  Missing identity defaults to the supplied catalog, start to 0, through to the
  supplied logical time, and invocations to empty. Every supplied pin, time and
  invocation is still validated; incomplete history does not excuse bad data.
- `request` accepts `identity` and `tool_ids` (an ordered array of names), defaulting
  to the supplied catalog identity and no requested names. Requested names must
  be unique and present in the pinned catalog. Supplying stale pins refuses.
- With complete history, only eligible unused unrequested tools become names-only
  stubs. Used, ineligible and explicitly requested tools retain full schemas.
  Incomplete history keeps all schemas full. This policy is entirely delegated
  to `projected_planning.assemble`, not reimplemented in the command.
- `limits` may override existing `tool_deferral.Limits` fields only:
  `max_tools`, `max_invocations`, `max_requested`, `max_id_bytes`,
  `max_schema_bytes`, `max_catalog_bytes`, `max_history_bytes`,
  `max_request_bytes`, `max_output_bytes`. Defaults are those of `Limits`;
  overrides must be exact integers from 1 through 16,777,216. Helper-specific
  cardinality, encoded-byte and pin checks still apply.
- `max_input_bytes` defaults to 4,194,304 and accepts exact integers from 1 through
  16,777,216, bounding the sum of the two compiled UTF-8 strings. The per-file
  read ceiling remains fixed regardless of this setting.

To prepare pins in local code, use the existing API rather than guessing the
catalog serialization:

```python
import hashlib
from dataclasses import asdict
from coglet_surface.tool_deferral import GrantedCatalog, Tool

raw = ' { "type" : "object" }\n'.encode('utf-8')
tool = Tool('observe', raw, hashlib.sha256(raw).hexdigest())
catalog = GrantedCatalog.from_tools('caller-granted', 7, (tool,))
config = {
    'catalog': {
        'identity': asdict(catalog.identity),
        'tools': [{'tool_id': tool.tool_id, 'schema': raw.decode('utf-8'),
                   'schema_sha256': tool.schema_sha256, 'eligible': True}],
    },
    'logical_time': 10,
    'previous_logical_time': 9,
    'history': {'identity': asdict(catalog.identity), 'start': 0, 'through': 10,
                'complete': True, 'invocations': []},
    'request': {'identity': asdict(catalog.identity), 'tool_ids': ['observe']},
}
```

The command emits only the gateway envelope, not a second expansion artifact.
Requested schemas are restored inside the user catalog string. No narrator tools,
wire contracts, authorization, or provider integration are changed by this slice.

Verification: `uv run --locked pytest -q tests/test_plan_cli.py`, then
`uv run --locked pytest -q`.
