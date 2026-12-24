"""Opt-in staged compaction of actual catalog-aware planning requests.

Import directly. Values only: no provider, summarizer, storage or ambient clock.
Only a non-None gateway_input is submittable; local controller state is not part
of the gateway payload. Existing planning assemblers remain opt-out.
"""
from dataclasses import dataclass, replace

from .planning_prompt import PromptTail, StablePrompt
from .prefix_compaction import Occupancy, PrefixController, PrefixDecision
from .projected_planning import PlanningRequest, assemble as assemble_projected
from .tool_deferral import Limits


def create_controller(stable, *, cut_bytes, now_ms, trusted_expires_ms,
                      hard_ceiling_bps=9000):
    """Bind a new controller to the exact serialized standing system string.

    The caller chooses a UTF-8 cut: only bytes before it may be summarized.
    Put any standing bytes that must remain exact in the suffix after the cut.
    This helper neither chooses the summary content nor vouches for its meaning.
    """
    if type(stable) is not StablePrompt:
        raise ValueError("expected StablePrompt")
    system = stable.build(PromptTail(None, None, None, None))["system"]
    return PrefixController.create(system, cut_bytes, now_ms, trusted_expires_ms,
                                   hard_ceiling_bps)


@dataclass(frozen=True)
class CompactedPlanning:
    """Keep controller even on NEEDS_SUMMARY; request is then absent."""

    controller: PrefixController
    decision: PrefixDecision
    request: PlanningRequest | None

    @property
    def gateway_input(self) -> dict[str, str] | None:
        return None if self.request is None else self.request.gateway_input


def assemble(controller, stable, tail, catalog, history, request, *, occupancy,
             logical_time, previous_logical_time, limits=Limits(),
             max_input_bytes=4194304):
    """Observe and compose atomically; return next state and actual request.

    logical_time is the caller's nonregressing logical millisecond clock for
    both controller observation and catalog history. The controller must have
    been created for this exact standing serialization, even after activation.
    Only system is replaced. Current tail and pinned catalog bytes use the
    ordinary projected planner unchanged. Byte limits apply to the final pair.

    Inclusive expiry or ceiling without staged work returns NEEDS_SUMMARY and
    no request (not an oversized fallback). Invalid inputs raise ValueError and
    publish neither state nor request; the original immutable controller remains
    usable. After activation callers own renewed expiry/occupancy observations
    and staging for the next generation, just as with PrefixController.observe.
    """
    if type(controller) is not PrefixController:
        raise ValueError("expected PrefixController")
    if type(max_input_bytes) is not int or not 1 <= max_input_bytes <= 16777216:
        raise ValueError("invalid finite input byte limit")
    # Reuse the existing validation, catalog projection, expansion and tail
    # encoding. Its largest supported bound is an intermediate allocation guard;
    # the caller's possibly smaller bound is checked on the actual output below.
    ordinary = assemble_projected(
        stable, tail, catalog, history, request, logical_time=logical_time,
        previous_logical_time=previous_logical_time, limits=limits,
        max_input_bytes=16777216)
    if controller.source_prefix != ordinary.system:
        raise ValueError("changed standing prefix; create a new controller")
    observation = controller.observe(logical_time, occupancy)
    if observation.decision is PrefixDecision.NEEDS_SUMMARY:
        return CompactedPlanning(observation.controller, observation.decision, None)
    size = len(observation.prefix.encode("utf-8")) + len(ordinary.user.encode("utf-8"))
    if size > max_input_bytes:
        raise ValueError("planning input byte limit")
    actual = replace(ordinary, system=observation.prefix, input_bytes=size)
    return CompactedPlanning(observation.controller, observation.decision, actual)
