"""Opt-in catalog-aware planning assembly; no calls, grants or ambient state.

Import directly. Only ``result.gateway_input`` goes to the existing gateway.
Catalog identity, logical time, expansion and byte accounting stay local. Schema
text is carried as a JSON string so its original UTF-8 bytes survive a decode;
no model-provided schema or projection is accepted as an expansion source.
"""
from dataclasses import dataclass

from .planning_prompt import PromptTail, StablePrompt
from .tool_deferral import Expansion, Limits, Projection, expand, project


@dataclass(frozen=True)
class PlanningRequest:
    """Immutable strings and local evidence; gateway_input returns a fresh map."""

    system: str
    user: str
    projection: Projection
    expansion: Expansion
    input_bytes: int

    @property
    def gateway_input(self) -> dict[str, str]:
        return {"system": self.system, "user": self.user}


def assemble(stable, tail, catalog, history, request, *, logical_time,
             previous_logical_time, limits=Limits(), max_input_bytes=4194304):
    """Build atomically or raise ValueError without publishing/mutating inputs.

    ``request`` selects names to expand from the original supplied pinned catalog;
    those schemas also remain full in this planning request. Incomplete history
    keeps all schemas full. The catalog's exact encoded JSON text is nested in
    user.observations.tool_catalog, alongside user.observations.observations.
    Other tail fields retain their StablePrompt layout. Standing kit/reply schema
    remain caller-owned; do not put a changing catalog into the standing prompt.

    max_input_bytes bounds the sum of UTF-8 system/user string bytes, not tokens
    or transport JSON overhead; limits separately bounds catalog projection and
    expansion. As with StablePrompt, callers bound tail/standing input sizes and
    must not mutate inputs concurrently. No request is sent or retained here.
    """
    if type(stable) is not StablePrompt or type(tail) is not PromptTail:
        raise ValueError("expected StablePrompt and PromptTail")
    if type(max_input_bytes) is not int or not 1 <= max_input_bytes <= 16777216:
        raise ValueError("invalid finite input byte limit")
    projection = project(catalog, history, request, logical_time=logical_time,
                         previous_logical_time=previous_logical_time, limits=limits)
    expansion = expand(catalog, request, limits=limits)
    gateway = stable.build(PromptTail(
        observations={"observations": tail.observations,
                      "tool_catalog": projection.encoded.decode("utf-8")},
        events=tail.events, goals=tail.goals, program=tail.program))
    size = sum(len(value.encode("utf-8")) for value in gateway.values())
    if size > max_input_bytes:
        raise ValueError("planning input byte limit")
    return PlanningRequest(gateway["system"], gateway["user"], projection,
                           expansion, size)
