# Projected planning requests (opt-in)

Import `coglet_surface.projected_planning` directly. `assemble` composes the
existing `tool_deferral.project`/`expand` and `StablePrompt.build`; it does not
change the legacy prompt builder, adapter catalog, grants, gateway protocol or
transport. There are no provider calls, hidden clocks or mutable session state.

```python
import hashlib
from coglet_surface.planning_prompt import StablePrompt, PromptTail
from coglet_surface.projected_planning import assemble
from coglet_surface.tool_deferral import GrantedCatalog, Tool, History, Request

raw = b' { "type": "object" }\n'
catalog = GrantedCatalog.from_tools('my-granted-tools', 1, (
    Tool('lookup', raw, hashlib.sha256(raw).hexdigest()),
))
standing = StablePrompt('planner', 'Request tool schemas by name when needed.',
                        ('request_schema',), {'type': 'object'})
tail = PromptTail({'question': 'What next?'}, [], [], None)
history = History(catalog.identity, 0, 10, True)
result = assemble(standing, tail, catalog, history, Request(catalog.identity),
                  logical_time=10, previous_logical_time=None)
gateway_input = result.gateway_input  # exactly {"system": str, "user": str}

# After validating an explicit model-selected name, use the ORIGINAL catalog:
expanded = assemble(standing, tail, catalog,
                    History(catalog.identity, 0, 11, True),
                    Request(catalog.identity, ('lookup',)),
                    logical_time=11, previous_logical_time=result.projection.logical_time)
assert expanded.expansion.entries[0].schema == raw
```

Keep identity/instructions/ordered kit/reply schema standing. The changing user
JSON retains `events`, `goals`, and `program`. Its `observations` becomes an object
with `observations` (the supplied observation value) and `tool_catalog` (the exact
projection JSON text as a string). Decode that catalog text to see ordered
names-only stubs or full schema strings; encoding a schema string back to UTF-8
recovers the original bytes, including whitespace. This representation avoids
parsing or normalizing schema content. Observation/model text is not a source of
schema authority. Never dispatch tools merely because a model selected a name.

The result keeps projection identity/time and encoded-byte accounting, plus the
explicit expansion, locally. Send only `gateway_input`, not the result object.
That property returns a fresh dict; modifying it does not change the result.
No history, catalog identity, or accounting fields are injected into the gateway
map. Caller-supplied observation text is still caller-controlled disclosure:
filter private data and enforce gateway grants before submitting anything.

A complete history must cover the supplied time window. Incomplete history
preserves every full schema. Supply the previous logical time across calls;
revision/pin mismatch, time regression, unknown/duplicate requests, invalid
prompt values, and exceeded limits raise `ValueError` without returning a request
or changing inputs. `Limits` bounds catalog/history/request/projection/expansion;
`max_input_bytes` (default 4 MiB, ceiling 16 MiB) separately bounds the sum of
UTF-8 system/user string bytes after assembly, not transport framing or tokens.
As with `StablePrompt`, callers must bound standing/tail inputs before assembly
and must not mutate inputs concurrently. No cache-hit, token, cost or latency
savings are claimed. Opt out by continuing to call `StablePrompt.build(tail)`.

Offline regression command:

```sh
PYTHONPATH=sdk/surface-python python3 -m pytest -q sdk/surface-python/tests/test_projected_planning.py sdk/surface-python/tests/test_tool_deferral.py sdk/surface-python/tests/test_planning_prompt.py
```
