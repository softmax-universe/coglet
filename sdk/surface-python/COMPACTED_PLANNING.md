# Staged compaction of planning requests

Import `coglet_surface.compacted_planning` directly to opt in. This composer
joins the caller-owned [prefix controller](coglet_surface/prefix_compaction.py)
to [catalog-aware planning](coglet_surface/projected_planning.py). Existing
`StablePrompt.build`, projected planning, package exports and the CLI do not
change. No provider call, summarizer, persistence, wall clock, cache-hit claim or
new disclosure/actuation authority is introduced.

## Caller sequence

```python
from coglet_surface.compacted_planning import assemble, create_controller
from coglet_surface.planning_prompt import PromptTail, StablePrompt
from coglet_surface.prefix_compaction import Occupancy, ProducedSummary
from coglet_surface.tool_deferral import GrantedCatalog, History, Request

stable = StablePrompt("planner", "Long standing instructions", ("observe",), {})
tail = PromptTail({"seen": "latest"}, [], ["plan"], None)
source = stable.build(tail)["system"]
# Caller chooses the replaceable byte prefix. Preserve kit/reply-schema suffix.
cut = len(source[:source.index(',"kit":')].encode("utf-8"))
controller = create_controller(stable, cut_bytes=cut, now_ms=0,
                               trusted_expires_ms=100)
# Produce elsewhere for exactly this binding; staging never changes live bytes.
controller = controller.stage(1, ProducedSummary(controller.binding, "Summary"))
catalog = GrantedCatalog.from_tools("granted", 0, ())
history = History(catalog.identity, 0, 10, True)
result = assemble(controller, stable, tail, catalog, history,
                  Request(catalog.identity), occupancy=Occupancy(89, 100),
                  logical_time=10, previous_logical_time=None)
controller = result.controller
assert result.gateway_input == stable.build(PromptTail(
    {"observations": tail.observations, "tool_catalog": "[]"},
    tail.events, tail.goals, tail.program))
```

Retain the returned controller after each successful composition, including
`NEEDS_SUMMARY`. `result.request` is the actual `PlanningRequest` (system, user,
projection, expansion and final UTF-8 byte count), or `None`. Only send
`result.gateway_input` when non-`None`; it contains exactly system/user strings,
not controller state or local catalog identity metadata. Maps are fresh values.

At inclusive expiry or the inclusive occupancy ceiling, staged text replaces
only the chosen system prefix. Missing staged text returns `NEEDS_SUMMARY` with
both request and gateway input absent, never a fallback request. The original
standing serialization must still match `controller.source_prefix` exactly,
even after compaction; create a new controller explicitly for changed standing
inputs. A trusted `PrefixController.restore(snapshot)` preserves this binding
and reproduces the request for the same ordinary inputs and observations.

The cut is caller policy, not inferred from JSON fields. Summary text is an
opaque system string and need not retain the original JSON layout; the composer
does not validate its semantic fidelity. Keep required instructions and exact
standing bytes after the cut. Catalog schemas never enter the replaceable
prefix: projection/expansion always uses the original pinned catalog. The
current volatile tail is serialized by the existing projected planner unchanged,
including exact schema text nested as JSON strings. Do not mutate input
containers concurrently.

`logical_time` is the caller's logical millisecond clock, shared with the catalog
history (`history.through` must equal it). Occupancy uses any one caller-chosen
unit, without token estimation. After activation, expiry is not renewed and
occupancy is not recomputed; the caller owns the next observations, optional
`set_expiry`, and staging for the next generation. Snapshots remain caller-owned
trusted data, not authenticated authority.

`max_input_bytes` bounds final system plus user UTF-8 bytes, not tokens or
transport overhead. The projected planner also retains its 16 MiB intermediate
allocation bound; catalog `Limits` still apply independently. Invalid inputs,
stale bindings and exceeded byte limits raise `ValueError` without publishing a
request or changing the input controller. Nothing is sent or stored here.

## Acceptance

The configured harness is pytest from `pyproject.toml`'s dev dependency group:

```sh
uv run --project sdk/surface-python --group dev python -m pytest \
  sdk/surface-python/tests/test_compacted_planning.py \
  sdk/surface-python/tests/test_prefix_compaction.py \
  sdk/surface-python/tests/test_projected_planning.py -v
```

Named public-interface tests cover warm exact system bytes, expiry/exact-ceiling
activation in gateway input, missing-summary refusal, stale standing bindings,
and snapshot replay with identical catalog projections. No test claims a live
provider cache hit or token saving.
