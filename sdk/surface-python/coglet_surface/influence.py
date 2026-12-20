"""Caller-owned, opt-in outcome influence. No reader, provider or persistence.

Only explicitly supplied, already-authorized (id, revision) pairs are ranked.
Text/provenance remain with the caller. Integer math and canonical snapshots
match sdk/memory/src/influence.rs v1. Callers must serialize access to a Ledger.
"""
from dataclasses import dataclass
from enum import Enum
import json

LEDGER_VERSION = 1
MIN_SCORE_PERMILLE = -1000
MAX_SCORE_PERMILLE = 1000
PPM = 1_000_000
PRIOR_OUTCOMES = 4
MAX_ID_BYTES = 128
MAX_TRACKED_RECORDS = 2048
MAX_EPISODES = 256
MAX_SERVED_PER_EPISODE = 8
MAX_OUTCOMES_PER_RECORD = 1_000_000
MAX_LEDGER_BYTES = 1024 * 1024
U64_MAX = (1 << 64) - 1
I64_MIN = -(1 << 63)
I64_MAX = (1 << 63) - 1


class InfluenceError(ValueError):
    """Atomic refusal, with a stable reference-style ``code`` and detail."""

    def __init__(self, code, detail=""):
        self.code = code
        self.detail = detail
        super().__init__(code + (": " + detail if detail else ""))


class Feedback(Enum):
    APPLIED = "applied"
    DUPLICATE = "duplicate"


@dataclass(frozen=True)
class Candidate:
    id: str
    revision: int


@dataclass(frozen=True)
class Ranked:
    id: str
    revision: int
    weight_ppm: int


def _integer(value, low, high, detail):
    if type(value) is not int or not low <= value <= high:
        raise InfluenceError("invalid", detail)
    return value


def _id(value):
    # Bound work before encoding; reject surrogates and Unicode Cc, like Rust.
    if type(value) is not str or not 1 <= len(value) <= MAX_ID_BYTES:
        raise InfluenceError("invalid", "id")
    if any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value):
        raise InfluenceError("invalid", "id")
    try:
        size = len(value.encode("utf-8"))
    except UnicodeError as error:
        raise InfluenceError("invalid", "id") from error
    if size > MAX_ID_BYTES:
        raise InfluenceError("invalid", "id")
    return value


def _trunc(numerator, denominator):
    return (1 if numerator >= 0 else -1) * (abs(numerator) // denominator)


def _weight(tally):
    return _trunc(tally["sum_permille"] * 1000,
                  tally["count"] + PRIOR_OUTCOMES)


def boosted_score(base, weight_ppm):
    """Saturating u64 base * (1 + clamped weight/2), truncating as Rust."""
    _integer(base, 0, U64_MAX, "base")
    _integer(weight_ppm, I64_MIN, I64_MAX, "weight")
    factor = PPM + _trunc(max(-PPM, min(PPM, weight_ppm)), 2)
    return min(U64_MAX, base * factor // PPM)


def _encode(state):
    # Field insertion order is part of Rust's canonical format. Maps are sorted
    # explicitly (episode keys numerically, not JSON's lexicographic sort_keys).
    encoder = json.JSONEncoder(ensure_ascii=False, separators=(",", ":"),
                               allow_nan=False)
    out = bytearray()
    for chunk in encoder.iterencode(state):
        raw = chunk.encode("utf-8")
        if len(out) + len(raw) > MAX_LEDGER_BYTES:
            raise InfluenceError("limit", "bytes")
        out.extend(raw)
    return bytes(out)


class Ledger:
    """Bounded in-memory ledger; every mutation validates a replacement first.

    ``serve`` consumes strictly increasing caller episode numbers. Evicted
    episodes cannot be reused or scored; their folded weights survive. Serving
    a new revision resets only that record's tally. No authorization is inferred.
    """

    def __init__(self):
        self._state: dict = dict(version=LEDGER_VERSION, last_episode=0,
                           evicted_through=0, records={}, episodes={})

    @property
    def last_episode(self):
        return self._state["last_episode"]

    @property
    def evicted_through(self):
        return self._state["evicted_through"]

    @property
    def tracked_records(self):
        return len(self._state["records"])

    @property
    def retained_episodes(self):
        return len(self._state["episodes"])

    def weight_ppm(self, id, revision):
        _id(id)
        _integer(revision, 1, U64_MAX, "revision")
        tally = self._state["records"].get(id)
        return _weight(tally) if tally and tally["revision"] == revision else 0

    def rank(self, candidates):
        """Return metadata only, weight descending then opaque ID ascending.

        Exact list/tuple only: no unbounded iterator or caller callback is run.
        At most eight candidates; no candidates are added, removed or rewritten.
        """
        if type(candidates) not in (list, tuple):
            raise InfluenceError("invalid", "candidates")
        if len(candidates) > MAX_SERVED_PER_EPISODE:
            raise InfluenceError("limit", "candidates")
        seen, ranked = set(), []
        for candidate in candidates:
            if type(candidate) is not Candidate:
                raise InfluenceError("invalid", "candidate")
            _id(candidate.id)
            _integer(candidate.revision, 1, U64_MAX, "revision")
            if candidate.id in seen:
                raise InfluenceError("invalid", "candidate")
            seen.add(candidate.id)
            ranked.append(Ranked(candidate.id, candidate.revision,
                                 self.weight_ppm(candidate.id, candidate.revision)))
        return tuple(sorted(ranked, key=lambda row: (-row.weight_ppm, row.id)))

    def _copy(self) -> dict:
        state = self._state
        return dict(version=state["version"], last_episode=self.last_episode,
                    evicted_through=self.evicted_through,
                    records={id: dict(t) for id, t in state["records"].items()},
                    episodes={n: dict(served=dict(e["served"]),
                                      outcomes=dict(e["outcomes"]))
                              for n, e in state["episodes"].items()})

    def _commit(self, state):
        state["records"] = dict(sorted(state["records"].items()))
        # Served/outcome maps are likewise canonical opaque-ID order.
        for episode in state["episodes"].values():
            for field in ("served", "outcomes"):
                episode[field] = dict(sorted(episode[field].items()))
        _encode(state)  # Byte refusal must precede publication, even eviction.
        self._state = state

    def serve(self, episode, candidates):
        """Rank and bind exact pairs; empty serves and replay refuse atomically."""
        _integer(episode, 1, U64_MAX, "episode")
        if episode <= self.last_episode:
            raise InfluenceError("episode_order")
        ranked = self.rank(candidates)
        if not ranked:
            raise InfluenceError("invalid", "candidates")
        state = self._copy()
        records, episodes = state["records"], state["episodes"]
        served = {}
        for row in ranked:
            tally = records.get(row.id)
            if tally and row.revision < tally["revision"]:
                raise InfluenceError("stale")
            if tally is None or row.revision > tally["revision"]:
                records[row.id] = dict(revision=row.revision, count=0, sum_permille=0)
            served[row.id] = row.revision
        episodes[str(episode)] = dict(served=served, outcomes={})
        state["last_episode"] = episode
        if len(episodes) > MAX_EPISODES:
            oldest = next(iter(episodes))
            del episodes[oldest]
            state["evicted_through"] = int(oldest)
        if len(records) > MAX_TRACKED_RECORDS:
            referenced = {id for e in episodes.values() for id in e["served"]}
            state["records"] = {id: t for id, t in records.items()
                                if t["count"] or id in referenced}
        if len(state["records"]) > MAX_TRACKED_RECORDS:
            raise InfluenceError("limit", "records")
        self._commit(state)
        return ranked

    def record_outcome(self, episode, id, revision, score_permille):
        _integer(episode, 0, U64_MAX, "episode")
        _id(id)
        _integer(revision, 1, U64_MAX, "revision")
        if type(score_permille) is not int or not -1000 <= score_permille <= 1000:
            raise InfluenceError("score_range")
        served = self._state["episodes"].get(str(episode))
        if served is None:
            if episode and episode <= self.evicted_through:
                raise InfluenceError("evicted")
            raise InfluenceError("unknown_episode")
        if id not in served["served"]:
            raise InfluenceError("not_served")
        if served["served"][id] != revision:
            raise InfluenceError("revision_mismatch")
        if id in served["outcomes"]:
            if served["outcomes"][id] == score_permille:
                return Feedback.DUPLICATE
            raise InfluenceError("conflict")
        tally = self._state["records"][id]
        if tally["revision"] != revision:
            raise InfluenceError("stale")
        if tally["count"] >= MAX_OUTCOMES_PER_RECORD:
            raise InfluenceError("limit", "outcomes")
        state = self._copy()
        state["records"][id]["count"] += 1
        state["records"][id]["sum_permille"] += score_permille
        state["episodes"][str(episode)]["outcomes"][id] = score_permille
        self._commit(state)
        return Feedback.APPLIED

    def encode(self):
        """Return compact canonical v1 JSON bytes, never persist them implicitly."""
        return _encode(self._state)

    def digest(self):
        """FNV-1a replay equality only; not an authority/security hash."""
        value = 0xcbf29ce484222325
        for byte in self.encode():
            value = ((value ^ byte) * 0x100000001b3) & U64_MAX
        return value

    @classmethod
    def decode(cls, raw):
        """Restore only bounded, canonical, fully validated reference v1 state.

        Snapshots are caller-owned trusted data, not signed evidence. Validation
        proves internal consistency, not that outcomes actually happened.
        """
        if type(raw) is not bytes:
            raise InfluenceError("invalid", "snapshot bytes")
        if len(raw) > MAX_LEDGER_BYTES:
            raise InfluenceError("limit", "bytes")
        # Refuse excessive nesting before invoking the recursive JSON parser.
        depth, quoted, escaped = 0, False, False
        for byte in raw:
            if quoted:
                if escaped:
                    escaped = False
                elif byte == 92:
                    escaped = True
                elif byte == 34:
                    quoted = False
            elif byte == 34:
                quoted = True
            elif byte in (91, 123):
                depth += 1
                if depth > 4:
                    raise InfluenceError("invalid", "snapshot depth")
            elif byte in (93, 125):
                depth -= 1
        def integer(text):
            if len(text) > 20:
                raise InfluenceError("invalid", "snapshot integer")
            return int(text)
        def reject(_):
            raise InfluenceError("invalid", "snapshot number")
        def pairs(items):
            out = {}
            for key, value in items:
                if key in out:
                    raise InfluenceError("invalid", "duplicate key")
                out[key] = value
            return out
        try:
            state = json.loads(raw.decode("utf-8"), parse_int=integer,
                               parse_float=reject, parse_constant=reject,
                               object_pairs_hook=pairs)
            cls._validate(state)
            ledger = cls()
            # Rebuild order explicitly, never trust the supplied JSON ordering.
            ledger._commit(dict(version=state["version"],
                                last_episode=state["last_episode"],
                                evicted_through=state["evicted_through"],
                                records={id: dict(revision=t["revision"], count=t["count"],
                                                  sum_permille=t["sum_permille"])
                                         for id, t in state["records"].items()},
                                episodes={n: dict(served=state["episodes"][n]["served"],
                                                  outcomes=state["episodes"][n]["outcomes"])
                                          for n in sorted(state["episodes"], key=int)}))
            if ledger.encode() != raw:
                raise InfluenceError("invalid", "noncanonical")
            return ledger
        except (UnicodeError, ValueError, TypeError, KeyError, RecursionError) as error:
            if isinstance(error, InfluenceError):
                raise
            raise InfluenceError("invalid", "snapshot") from error

    @staticmethod
    def _validate(state):
        def fields(value, names):
            if type(value) is not dict or set(value) != set(names):
                raise InfluenceError("invalid", "snapshot fields")
        fields(state, ("version", "last_episode", "evicted_through", "records", "episodes"))
        _integer(state["version"], LEDGER_VERSION, LEDGER_VERSION, "version")
        last = _integer(state["last_episode"], 0, U64_MAX, "last_episode")
        evicted = _integer(state["evicted_through"], 0, last, "evicted_through")
        records, episodes = state["records"], state["episodes"]
        if type(records) is not dict or type(episodes) is not dict:
            raise InfluenceError("invalid", "snapshot maps")
        if len(records) > MAX_TRACKED_RECORDS or len(episodes) > MAX_EPISODES:
            raise InfluenceError("limit", "snapshot")
        retained = {}
        for id, tally in records.items():
            _id(id)
            fields(tally, ("revision", "count", "sum_permille"))
            _integer(tally["revision"], 1, U64_MAX, "revision")
            count = _integer(tally["count"], 0, MAX_OUTCOMES_PER_RECORD, "count")
            _integer(tally["sum_permille"], -1000 * count, 1000 * count, "sum")
        for number, episode in episodes.items():
            if not number.isascii() or not number.isdecimal() or len(number) > 20:
                raise InfluenceError("invalid", "episode key")
            _integer(int(number), max(1, evicted + 1), last, "episode")
            if str(int(number)) != number:
                raise InfluenceError("invalid", "episode key")
            fields(episode, ("served", "outcomes"))
            served, outcomes = episode["served"], episode["outcomes"]
            if type(served) is not dict or type(outcomes) is not dict:
                raise InfluenceError("invalid", "episode maps")
            if not 1 <= len(served) <= MAX_SERVED_PER_EPISODE or len(outcomes) > len(served):
                raise InfluenceError("invalid", "served bound")
            for id, revision in served.items():
                if id not in records:
                    raise InfluenceError("invalid", "untracked served")
                _integer(revision, 1, records[id]["revision"], "served revision")
            for id, score in outcomes.items():
                if id not in served:
                    raise InfluenceError("invalid", "unserved outcome")
                _integer(score, -1000, 1000, "score")
                if records[id]["revision"] == served[id]:
                    count, total = retained.get(id, (0, 0))
                    retained[id] = (count + 1, total + score)
        for id, tally in records.items():
            count, total = retained.get(id, (0, 0))
            residual = tally["count"] - count
            if not 0 <= residual <= evicted:
                raise InfluenceError("invalid", "residual count")
            _integer(tally["sum_permille"] - total, -1000 * residual,
                     1000 * residual, "residual sum")
