#!/usr/bin/env python3
"""Bound a receiver-minus-origin offset from trusted supervisor observations.

Both brackets MUST use the same supervisor's monotonic microsecond clock.
Each runtime sample must come from its live native clock, not runtime.time,
configuration, wall time, a WAL scan, or another runtime's identity. This tool
performs no discovery, enrollment, runtime entry or network IO.
"""
import argparse
import json
import sys

I64_MIN, I64_MAX = -(1 << 63), (1 << 63) - 1
U64_MAX = (1 << 64) - 1


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate JSON member')
        result[key] = value
    return result


def integer(value, low, high):
    if type(value) is not int or not low <= value <= high:
        raise ValueError("integer outside supported range")
    return value


def sample(value):
    fields = {"runtime_id", "instance", "logical_us", "before_us", "after_us"}
    if not isinstance(value, dict) or set(value) != fields:
        raise ValueError("closed native sample schema required")
    for name in ("runtime_id", "instance"):
        if not isinstance(value[name], str) or not 1 <= len(value[name]) <= 128:
            raise ValueError("live runtime identity and instance required")
    logical = integer(value["logical_us"], 0, U64_MAX)
    before = integer(value["before_us"], 0, U64_MAX)
    after = integer(value["after_us"], before, U64_MAX)
    return logical, before, after


def calibrate(origin, receiver, *, max_uncertainty_us, max_span_us):
    """Return a midpoint plus an inclusive conservative error interval.

    A logical sample L bracketed by B,A has logical-minus-supervisor intercept
    in [L-A,L-B]. Subtract those intervals to compare advancing runtimes at
    the same supervisor instant, even when the observations are sequential.
    The trusted caller must invalidate this mapping on either runtime restart.
    """
    budget = integer(max_uncertainty_us, 0, I64_MAX)
    span = integer(max_span_us, 1, I64_MAX)
    o, ob, oa = sample(origin)
    r, rb, ra = sample(receiver)
    if origin["runtime_id"] == receiver["runtime_id"]:
        raise ValueError("distinct runtimes required")
    if max(oa, ra) - min(ob, rb) > span:
        raise ValueError("observations exceed startup span")
    low = integer(r - o + ob - ra, I64_MIN, I64_MAX)
    high = integer(r - o + oa - rb, I64_MIN, I64_MAX)
    offset = (low + high) // 2
    uncertainty = max(offset - low, high - offset)
    if uncertainty > budget:
        raise ValueError("paired clock uncertainty exceeds budget")
    return {"schema": "paired-runtime-clock/v1", "origin": origin.copy(),
            "receiver": receiver.copy(), "receiver_clock_offset": offset,
            "offset_lower_us": low, "offset_upper_us": high,
            "uncertainty_us": uncertainty}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--max-uncertainty-us", required=True, type=int)
    parser.add_argument("--max-span-us", required=True, type=int)
    args = parser.parse_args()
    try:
        # Metadata only, bounded input; never accept provider output or secrets.
        data = sys.stdin.read(8193)
        if len(data) > 8192:
            raise ValueError("sample input too large")
        pair = json.loads(data, object_pairs_hook=unique_object)
        if not isinstance(pair, dict) or set(pair) != {"origin", "receiver"}:
            raise ValueError("origin and receiver samples required")
        result = calibrate(**pair, max_uncertainty_us=args.max_uncertainty_us,
                           max_span_us=args.max_span_us)
    except (ValueError, TypeError) as error:
        parser.error(str(error))
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()