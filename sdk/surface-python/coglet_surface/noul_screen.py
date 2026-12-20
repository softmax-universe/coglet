"""Optional, pure local Noul-screen helper; not a wire protocol or guest SDK.

Import this module directly::

    from coglet_surface.noul_screen import (
        ScreenFallback, ScreenProceed, ScreenSkip, screen_noul,
    )

It is not re-exported from ``coglet_surface``. Distinct from ``route_noul``
(confidence via max(P(true), P(false))) and from any weighted composite owner.
Callers supply already-recorded P(true) and a threshold in integer millionths.
Nothing here calls a backend, executes an effect, or grants authority.
"""
from __future__ import annotations

from dataclasses import dataclass

from .decision import probability_millionths


@dataclass(frozen=True)
class ScreenProceed:
    """Recommend a separate downstream call. Not a grant or effect."""

    p_true: int

    def __bool__(self) -> bool:
        return True


@dataclass(frozen=True)
class ScreenSkip:
    """Recorded P(true) is below threshold; do not call downstream."""

    p_true: int

    def __bool__(self) -> bool:
        return False


@dataclass(frozen=True)
class ScreenFallback:
    """Missing or malformed recorded P(true); never treat as proceed."""

    def __bool__(self) -> bool:
        return False


def screen_noul(p_true: object, *, threshold: int) -> ScreenProceed | ScreenSkip | ScreenFallback:
    """Recommend a downstream call iff raw P(true) >= threshold.

    Invalid threshold raises ValueError (configuration). Missing, malformed,
    nonfinite, or out-of-range P(true) returns ScreenFallback and never
    proceeds. Equality with the threshold proceeds. This is not
    max(P(true), P(false)) confidence routing.
    """
    probability_millionths(threshold)
    try:
        recorded = probability_millionths(p_true)  # type: ignore[arg-type]
    except (TypeError, ValueError):
        return ScreenFallback()
    if recorded >= threshold:
        return ScreenProceed(recorded)
    return ScreenSkip(recorded)
