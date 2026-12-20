"""Pure top-K selection over caller-owned recorded integer embedding results.

Import this submodule directly. All inputs must already be authorized by the
caller. No provider, network, clock, persistence, index, rendering, forgetting,
or prompt injection occurs. This helper neither authenticates recordings nor
makes them authoritative. Callers serialize access to mutable input containers.
"""
from dataclasses import dataclass
from math import isqrt

from .recall_selection import (
    MAX_HITS, MAX_ID_BYTES, MAX_RECORDS, MAX_TEXT_BYTES, PPM,
    _integer, _sequence, _text,
)

MAX_DIMENSIONS = 256
MIN_COMPONENT = -32768
MAX_COMPONENT = 32767
MAX_OUTPUT_TEXT_BYTES = MAX_HITS * (MAX_ID_BYTES + MAX_TEXT_BYTES)


@dataclass(frozen=True, slots=True)
class EmbeddingRecord:
    """Already-authorized text and recorded i16 vector, not a provider request."""
    id: str
    text: str
    vector: tuple[int, ...] | list[int]
    weight_permille: int = 1000


@dataclass(frozen=True, slots=True)
class EmbeddingHit:
    """Detached immutable result; original text is unrendered data."""
    id: str
    text: str
    score: int
    similarity_ppm: int


def _vector(value: list[int] | tuple[int, ...], dimension: int) -> None:
    _sequence(value, MAX_DIMENSIONS, 'vector')
    if not value or len(value) != dimension:
        raise ValueError('vector dimension mismatch or empty vector')
    for component in value:
        _integer(component, 'vector component', MIN_COMPONENT, MAX_COMPONENT)


def _cosine_ppm(a: list[int] | tuple[int, ...], b: list[int] | tuple[int, ...]) -> int:
    # Same integer profile as sdk/memory/src/recall.rs. Truncate signed division
    # toward zero (Python // would round negative similarities down instead).
    dot = sum(x * y for x, y in zip(a, b))
    norm_a = sum(x * x for x in a)
    norm_b = sum(y * y for y in b)
    denominator = isqrt(norm_a * norm_b * PPM * PPM)
    if denominator == 0:
        return 0
    magnitude = abs(dot) * PPM * PPM // denominator
    return -magnitude if dot < 0 else magnitude


def select_embedding_recall(
    records: list[EmbeddingRecord] | tuple[EmbeddingRecord, ...],
    query_vector: list[int] | tuple[int, ...],
    *,
    baseline_ppm: int = 300_000,
    limit: int = MAX_HITS,
) -> tuple[EmbeddingHit, ...]:
    """Rank recorded vectors above baseline, weighted, then ascending ID.

    i16 components (exact int, never bool/float) and 1..256 dimensions are
    required. At most 2048 exact EmbeddingRecords and 0..8 hits; baseline is
    0..999999 ppm and weights 1..100000 permille. All records must have the
    query's dimension. Zero vectors have similarity zero and cannot qualify.

    Similarity is integer cosine ppm. Relevance is
    max(0, similarity-baseline)*3000//(1000000-baseline), and the final score is
    relevance*weight_permille//1000. Only positive final scores are returned.
    Whole-batch validation precedes arithmetic even at limit=0. Invalid input
    raises ValueError without mutation or retained state. No inputs are clamped.
    """
    _sequence(records, MAX_RECORDS, 'records')
    _sequence(query_vector, MAX_DIMENSIONS, 'query vector')
    _vector(query_vector, len(query_vector))
    _integer(baseline_ppm, 'baseline_ppm', 0, PPM - 1)
    _integer(limit, 'limit', 0, MAX_HITS)
    seen = set()
    for record in records:
        if type(record) is not EmbeddingRecord:
            raise ValueError('records must contain EmbeddingRecord values')
        _text(record.id, MAX_ID_BYTES, 'id', identifier=True)
        if record.id in seen:
            raise ValueError('duplicate record id')
        seen.add(record.id)
        _text(record.text, MAX_TEXT_BYTES, 'record text')
        if not record.text:
            raise ValueError('record text must not be empty')
        _vector(record.vector, len(query_vector))
        _integer(record.weight_permille, 'weight_permille', 1, 100_000)
    hits = []
    for record in records:
        similarity = _cosine_ppm(query_vector, record.vector)
        relevance = max(0, similarity - baseline_ppm) * 3000 // (PPM - baseline_ppm)
        score = relevance * record.weight_permille // 1000
        if score > 0:
            hits.append(EmbeddingHit(record.id, record.text, score, similarity))
    hits.sort(key=lambda hit: (-hit.score, hit.id))
    return tuple(hits[:limit])
