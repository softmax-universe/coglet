"""Caller-owned, value-only Box validation and confidence routing.

Import directly from ``coglet_surface.box``; no provider or wire integration.
Only exact integer pixel edges are supported: origin at the top-left, x right,
y down, [left, right) x [top, bottom). Units are never inferred or converted.
"""
from __future__ import annotations

from dataclasses import dataclass

from .decision import Escalation, EscalationReason, probability_millionths

__all__ = ['MAX_IMAGE_DIMENSION', 'PIXEL_EDGES_HALF_OPEN', 'Rectangle',
           'BoxAnswer', 'BoxSelection', 'route_box']

# Two signed-31-bit positive dimensions have area < 2**63; all edges and
# differences fit signed 32-bit. Reject larger Python ints rather than wrap.
MAX_IMAGE_DIMENSION = (1 << 31) - 1
PIXEL_EDGES_HALF_OPEN = 'pixel_edges_half_open'


@dataclass(frozen=True)
class Rectangle:
    """Untrusted local record until route_box validates it against an image."""

    left: int
    top: int
    right: int
    bottom: int


@dataclass(frozen=True)
class BoxAnswer:
    """Recorded local value, not an authenticated recording or generated type.

    Confidence is integer millionths, not a grounding-accuracy guarantee.
    Optional IDs are exact caller-owned labels, not authority or provenance.
    """

    box: Rectangle
    confidence: int
    question_id: str | None = None
    request_id: str | None = None


@dataclass(frozen=True)
class BoxSelection:
    """Validated rectangle data only; never permission to click/crop/disclose."""

    rectangle: Rectangle
    confidence: int


def _binding(value: object) -> None:
    if value is None:
        return
    if type(value) is not str or not value:
        raise ValueError('binding must be None or a nonempty UTF-8 label')
    try:
        size = len(value.encode('utf-8'))
    except UnicodeEncodeError:
        raise ValueError('binding must be UTF-8') from None
    if size > 1024:
        raise ValueError('binding must be <=1024 UTF-8 bytes')


def route_box(answer: object, *, width: int, height: int, coordinates: str,
              threshold: int, question_id: str | None = None,
              request_id: str | None = None) -> BoxSelection | Escalation:
    """Validate recorded geometry, then select iff confidence >= threshold.

    Configuration errors raise ValueError: width/height must be exact ints in
    1..MAX_IMAGE_DIMENSION, coordinates must be PIXEL_EDGES_HALF_OPEN, threshold
    must be exact integer millionths in 0..1_000_000. No bools/floats/coercion.

    Missing/malformed answers, invalid edges/confidence/IDs, or missing/wrong
    bindings when expected IDs are supplied return INVALID_ANSWER. An Exception
    instance returns BACKEND_ERROR, low confidence returns LOW_CONFIDENCE.
    Geometry is checked even below threshold; nothing is clamped or repaired.
    The full image (0, 0, width, height) is valid; empty rectangles are not.

    This does no I/O, invokes no callbacks, changes no inputs, and infers no
    authority. Caller owns image/recording provenance and any later escalation
    or effects. ID comparisons only check consistency with supplied labels.
    """
    for dimension in (width, height):
        if type(dimension) is not int or not 1 <= dimension <= MAX_IMAGE_DIMENSION:
            raise ValueError('image dimensions must be exact bounded positive integers')
    if type(coordinates) is not str or coordinates != PIXEL_EDGES_HALF_OPEN:
        raise ValueError('only explicit pixel_edges_half_open coordinates are supported')
    probability_millionths(threshold)
    _binding(question_id)
    _binding(request_id)
    if issubclass(type(answer), Exception):
        return Escalation(EscalationReason.BACKEND_ERROR)
    if type(answer) is not BoxAnswer:
        return Escalation(EscalationReason.INVALID_ANSWER)
    try:
        confidence = probability_millionths(answer.confidence)
        _binding(answer.question_id)
        _binding(answer.request_id)
        if ((question_id is not None and answer.question_id != question_id)
                or (request_id is not None and answer.request_id != request_id)):
            raise ValueError('recorded answer binding mismatch')
        box = answer.box
        if type(box) is not Rectangle:
            raise ValueError('box must be a Rectangle record')
        edges = (box.left, box.top, box.right, box.bottom)
        if any(type(edge) is not int for edge in edges):
            raise ValueError('edges must be exact integer pixels')
        if not (0 <= box.left < box.right <= width
                and 0 <= box.top < box.bottom <= height):
            raise ValueError('rectangle must be nonempty and inside image')
    except (ValueError, AttributeError):
        return Escalation(EscalationReason.INVALID_ANSWER)
    if confidence < threshold:
        return Escalation(EscalationReason.LOW_CONFIDENCE)
    # Snapshot validated values rather than returning the untrusted input record.
    return BoxSelection(Rectangle(*edges), confidence)
