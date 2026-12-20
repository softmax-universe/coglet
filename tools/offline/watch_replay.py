"""Offline watch wake proposals; no standing rules, kernels or dispatch installed."""

import argparse
import hashlib
import io
import importlib.util
from pathlib import Path
import re
import sys

# The repository's Surface SDK owns the expression evaluator. No code copy and
# no dynamic kernel/module loading from input (including from CLI arguments).
# Load the fixed stdlib-only source, not the package __init__ which pulls in
# CBOR/transport dependencies irrelevant to this offline report.
_spec = importlib.util.spec_from_file_location(
    "_coglet_offline_watch_expr",
    Path(__file__).resolve().parents[2] / "sdk/surface-python/coglet_surface/watch_expr.py")
assert _spec is not None and _spec.loader is not None
_expr = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = _expr
_spec.loader.exec_module(_expr)
Budget, EvalError, Exhausted, Limits = _expr.Budget, _expr.EvalError, _expr.Exhausted, _expr.Limits
evaluate, score = _expr.evaluate, _expr.score

from .common import InputError, buffered_jsonl, canonical, decode, read_bytes, regular_file

MAX_CONFIG_BYTES = 65_536
MAX_INPUT_BYTES = 4_194_304
MAX_RECORDS = 10_000
MAX_LINE_BYTES = 65_536
MAX_REPORT_BYTES = 2_097_152
MAX_OPERATIONS = 1_000_000
MAX_OUTPUT_BYTES = 65_536
MAX_TICK = (1 << 64) - 1
NAME = re.compile(r"[A-Za-z0-9_.:-]{1,64}\Z")
LIMITS = Limits(max_input_bytes=262_144, max_output_bytes=MAX_OUTPUT_BYTES)


def _fields(value, fields):
    return type(value) is dict and set(value) == set(fields)


def _integer(value, low, high):
    return type(value) is int and low <= value <= high


def _decode(raw):
    try:
        return decode(raw)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise InputError("invalid integer-only UTF-8 JSON") from exc


def _encoded(value):
    return canonical(value).encode("utf-8")


def _watches(raw):
    config = _decode(raw)
    if not _fields(config, ("watches",)):
        raise InputError("config must contain exactly watches")
    watches = config["watches"]
    if type(watches) is not list or not 1 <= len(watches) <= 64:
        raise InputError("expected 1..64 watches")
    names = set()
    admission = Budget(MAX_OPERATIONS)
    for watch in watches:
        if not _fields(watch, ("name", "expr", "every", "epsilon")):
            raise InputError("watch fields must be name, expr, every, epsilon")
        name = watch["name"]
        if type(name) is not str or not NAME.fullmatch(name) or name in names:
            raise InputError("invalid or duplicate watch name")
        names.add(name)
        if not _integer(watch["every"], 1, MAX_TICK):
            raise InputError("every must be a positive u64 tick interval")
        if not _integer(watch["epsilon"], 0, 1000):
            raise InputError("epsilon must be integer thousandths in 0..1000")
        # Changed without previous validates the complete AST and JSON but does
        # not evaluate the child. Reached Calls later explicitly refuse.
        evaluate({"op": "Changed", "expr": watch["expr"]}, {},
                 limits=LIMITS, budget=admission)
    return watches


def replay(config_bytes, observation_bytes, *, operations=MAX_OPERATIONS,
           output_bytes=MAX_OUTPUT_BYTES):
    """Return one complete deterministic report or refuse with no partial report.

    Inputs are immutable UTF-8 bytes. Each JSONL record is exactly {tick,
    observation}; ticks strictly increase, gaps are allowed, sampling is tick %
    every == 0. Changed sees the immediately preceding record, even unsampled.
    Each watch emits on a sampled rising edge only, in config order.
    """
    if type(config_bytes) is not bytes or type(observation_bytes) is not bytes:
        raise InputError("inputs must be bytes")
    if len(config_bytes) > MAX_CONFIG_BYTES or len(observation_bytes) > MAX_INPUT_BYTES:
        raise InputError("input byte limit exceeded")
    if not _integer(operations, 1, MAX_OPERATIONS):
        raise InputError("operations outside 1..1000000")
    if not _integer(output_bytes, 1, MAX_OUTPUT_BYTES):
        raise InputError("output bytes outside 1..65536")
    watches = _watches(config_bytes)
    data = buffered_jsonl(io.BytesIO(observation_bytes), MAX_INPUT_BYTES, MAX_RECORDS)
    above = {watch["name"]: False for watch in watches}
    previous = {}
    last_tick = None
    wakes = []
    count = 0
    report_size = 0
    for line in io.BytesIO(data):
        if len(line) > MAX_LINE_BYTES:
            raise InputError("observation line byte limit exceeded")
        record = _decode(line)
        if not _fields(record, ("tick", "observation")):
            raise InputError("record fields must be tick, observation")
        tick = record["tick"]
        if not _integer(tick, 0, MAX_TICK) or (last_tick is not None and tick <= last_tick):
            raise InputError("ticks must be strictly increasing u64 integers")
        budget = Budget(operations)
        observation = record["observation"]
        # Even records with no sampled watches must satisfy evaluator JSON
        # bounds; validation and retention share the observation's work meter.
        evaluate({"op": "Literal", "value": None}, observation,
                 limits=LIMITS, budget=budget)
        proposed = []
        for watch in watches:
            budget.charge()
            if tick % watch["every"]:
                continue
            kwargs = {} if last_tick is None else {"previous": previous}
            value = score(evaluate(watch["expr"], observation, limits=LIMITS,
                                   budget=budget, **kwargs))
            high = value > watch["epsilon"]
            if high and not above[watch["name"]]:
                proposed.append({"tick": tick, "reason": "watch:" + watch["name"],
                                 "score": value})
            above[watch["name"]] = high
        encoded = _encoded(proposed)
        budget.charge(len(encoded))
        if len(encoded) > output_bytes:
            raise Exhausted("per-observation output bytes")
        report_size += len(encoded)
        if report_size > MAX_REPORT_BYTES:
            raise Exhausted("report bytes")
        wakes.extend(proposed)
        previous, last_tick = observation, tick
        count += 1
    report = {"version": 1, "kind": "watch-wake-proposals", "score_scale": 1000,
              "config_sha256": hashlib.sha256(config_bytes).hexdigest(),
              "observations_sha256": hashlib.sha256(observation_bytes).hexdigest(),
              "operations": operations, "output_bytes": output_bytes,
              "observation_count": count, "wakes": wakes}
    report["digest"] = hashlib.sha256(_encoded(report)).hexdigest()
    if len(_encoded(report)) > MAX_REPORT_BYTES:
        raise Exhausted("report bytes")
    return report


def _bounded_int(value):
    if not value.isascii() or not value.isdecimal() or len(value) > 7:
        raise argparse.ArgumentTypeError("expected bounded positive integer")
    return int(value)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="recorded observation JSONL, or - for stdin")
    parser.add_argument("--config", required=True, help="watch AST config JSON")
    parser.add_argument("--operations", type=_bounded_int, default=MAX_OPERATIONS)
    parser.add_argument("--output-bytes", type=_bounded_int, default=MAX_OUTPUT_BYTES)
    args = parser.parse_args(argv)
    try:
        with regular_file(args.config, MAX_CONFIG_BYTES) as stream:
            config = read_bytes(stream, MAX_CONFIG_BYTES)
        if args.input == "-":
            observations = read_bytes(sys.stdin.buffer, MAX_INPUT_BYTES)
        else:
            with regular_file(args.input, MAX_INPUT_BYTES) as stream:
                observations = read_bytes(stream, MAX_INPUT_BYTES)
        report = replay(config, observations, operations=args.operations,
                        output_bytes=args.output_bytes)
        output = canonical(report)
    except (OSError, InputError, EvalError, RecursionError, UnicodeError) as exc:
        print(f"watch-replay: {exc}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
