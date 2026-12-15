#!/usr/bin/env python3
"""Offline, aggregate-only comparison of authorized model-call recordings."""
import argparse
import io
import json
import sys
from dataclasses import dataclass


class Invalid(Exception):
    """Only fixed, non-input-derived error codes may cross the CLI boundary."""


@dataclass(frozen=True)
class Limits:
    line_bytes: int = 1024 * 1024
    total_bytes: int = 64 * 1024 * 1024
    prefix_bytes: int = 8 * 1024 * 1024
    records: int = 100000
    report_bytes: int = 16384

    def validate(self):
        hard = Limits()
        for name in self.__dataclass_fields__:
            value = getattr(self, name)
            if type(value) is not int or not 1 <= value <= getattr(hard, name):
                raise Invalid("invalid_limit")


def integer(value):
    if type(value) is not int or not 0 <= value <= 2**63 - 1:
        raise Invalid("invalid_integer")
    return value


def object_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise Invalid("duplicate_field")
        result[key] = value
    return result


def utf8_size(text):
    # Check before allocating an encoded copy, including escaped JSON surrogates.
    size = 0
    for char in text:
        cp = ord(char)
        if 0xD800 <= cp <= 0xDFFF:
            raise Invalid("invalid_unicode")
        size += 1 if cp < 128 else 2 if cp < 2048 else 3 if cp < 65536 else 4
    return size


def text(value, nonempty=False):
    if not isinstance(value, str) or (nonempty and not value):
        raise Invalid("invalid_text")
    utf8_size(value)
    return value


def ratio(numerator, denominator):
    return numerator / denominator if denominator else None


def analyze(stream, limits):
    """Read binary JSONL in its original order; never retain full recordings."""
    limits.validate()
    previous = {}
    routes, minds = set(), set()
    total = count = retained = pairs = shared = comparable_bytes = changes = 0
    input_known = cached_known = paired = input_sum = cached_sum = 0
    paired_input = paired_cached = positive_cached = 0
    last_time = None
    while True:
        # One sentinel byte detects exhaustion without an unbounded read. At
        # exact total/record limits EOF is probed without allocating a record.
        allowance = 0 if count >= limits.records else min(limits.line_bytes, limits.total_bytes - total)
        line = stream.readline(allowance + 1)
        if not line:
            break
        if count >= limits.records:
            raise Invalid("record_limit")
        if len(line) > allowance:
            raise Invalid("byte_limit")
        total += len(line)
        try:
            row = json.loads(line.decode("utf-8"), object_pairs_hook=object_pairs,
                             parse_constant=lambda _: (_ for _ in ()).throw(Invalid("invalid_json")))
        except (ValueError, UnicodeError, RecursionError):
            raise Invalid("invalid_json") from None
        if not isinstance(row, dict) or not set(row) <= {
                "route", "mind", "time_ms", "kit", "prompt", "usage"}:
            raise Invalid("invalid_fields")
        if not {"route", "mind", "time_ms", "kit", "prompt"} <= set(row):
            raise Invalid("missing_field")
        route = text(row["route"], True)
        mind = text(row["mind"], True)
        kit = text(row["kit"], True)
        prompt = text(row["prompt"])
        timestamp = integer(row["time_ms"])
        if last_time is not None and timestamp < last_time:
            raise Invalid("time_regression")
        last_time = timestamp
        usage = row.get("usage", {})
        if not isinstance(usage, dict) or not set(usage) <= {"input_tokens", "cached_input_tokens"}:
            raise Invalid("invalid_usage")
        for value in usage.values():
            integer(value)
        inp, cached = usage.get("input_tokens"), usage.get("cached_input_tokens")
        if cached is not None and inp is None:
            raise Invalid("cached_without_input")
        if cached is not None and cached > inp:
            raise Invalid("cached_exceeds_input")
        key = (route, mind)
        old = previous.get(key)
        size = utf8_size(prompt)
        next_retained = retained - (len(old[0]) if old else 0) + size
        if next_retained > limits.prefix_bytes:
            raise Invalid("prefix_limit")
        encoded = prompt.encode("utf-8")
        if old is not None:
            pairs += 1
            comparable_bytes += size
            changes += old[1] != kit
            common = 0
            for a, b in zip(old[0], encoded):
                if a != b:
                    break
                common += 1
            shared += common
        previous[key] = (encoded, kit)
        retained = next_retained
        routes.add(route)
        minds.add(mind)
        count += 1
        if inp is not None:
            input_known += 1
            input_sum += inp
        if cached is not None:
            cached_known += 1
            cached_sum += cached
            paired += 1
            paired_input += inp
            paired_cached += cached
            positive_cached += cached > 0
    return {
        "records": count, "source_bytes": total, "routes": len(routes),
        "minds": len(minds), "route_mind_groups": len(previous),
        "exact_byte_prefix": {
            "adjacent_group_pairs": pairs, "cold_records": count - pairs,
            "kit_changes": changes, "shared_bytes": shared,
            "compared_current_prompt_bytes": comparable_bytes,
            "shared_byte_fraction": ratio(shared, comparable_bytes),
        },
        "recorded_provider_usage": {
            "input_known_records": input_known, "input_unknown_records": count - input_known,
            "cached_known_records": cached_known, "cached_unknown_records": count - cached_known,
            "known_input_tokens": input_sum if input_known else None,
            "known_cached_input_tokens": cached_sum if cached_known else None,
            "paired_records": paired, "paired_input_tokens": paired_input if paired else None,
            "paired_cached_input_tokens": paired_cached if paired else None,
            "positive_cached_records": positive_cached if paired else None,
            "cached_token_fraction": ratio(paired_cached, paired_input),
            "coverage": "complete" if count and paired == count else "incomplete" if paired else "unknown",
        },
    }


def compare(before, after):
    bp, ap = before["recorded_provider_usage"], after["recorded_provider_usage"]
    byte_before = before["exact_byte_prefix"]["shared_byte_fraction"]
    byte_after = after["exact_byte_prefix"]["shared_byte_fraction"]
    complete = bp["coverage"] == ap["coverage"] == "complete"
    provider_known = complete and bp["cached_token_fraction"] is not None and ap["cached_token_fraction"] is not None
    return {
        "schema_version": 1,
        "scope": "offline_recordings_only_no_live_or_causal_claim",
        "before": before, "after": after,
        "comparison": {
            "exact_byte_fraction_delta": byte_after - byte_before if byte_before is not None and byte_after is not None else None,
            "provider_cached_fraction_delta": ap["cached_token_fraction"] - bp["cached_token_fraction"] if provider_known else None,
            "provider_outcome": "complete" if provider_known else "incomplete" if bp["paired_records"] or ap["paired_records"] else "unknown",
            "sample_alignment": "independent_unmatched_recordings",
        },
    }


def render(report, maximum):
    # Stop before buffering any report chunk that would exceed the budget.
    out = io.BytesIO()
    for chunk in json.JSONEncoder(sort_keys=True, separators=(",", ":"), allow_nan=False).iterencode(report):
        size = utf8_size(chunk)
        if out.tell() + size + 1 > maximum:
            raise Invalid("report_limit")
        out.write(chunk.encode("utf-8"))
    out.write(b"\n")
    return out.getvalue()


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # argparse's default error includes arbitrary input arguments/paths.
        raise Invalid("invalid_arguments")


def main(argv=None):
    try:
        parser = Parser(description=__doc__)
        parser.add_argument("--before", required=True)
        parser.add_argument("--after", required=True)
        for name in Limits.__dataclass_fields__:
            parser.add_argument("--max-" + name.replace("_", "-"), type=int,
                                default=getattr(Limits(), name))
        args = parser.parse_args(argv)
        limits = Limits(**{name: getattr(args, "max_" + name) for name in Limits.__dataclass_fields__})
        limits.validate()
        with open(args.before, "rb") as stream:
            before = analyze(stream, limits)
        with open(args.after, "rb") as stream:
            after = analyze(stream, limits)
        output = render(compare(before, after), limits.report_bytes)
        sys.stdout.buffer.write(output)
        return 0
    except Invalid as error:
        sys.stderr.write("prefix-cache: " + str(error) + "\n")
    except (OSError, ValueError, OverflowError, RecursionError):
        sys.stderr.write("prefix-cache: input_or_output_error\n")
    return 2


if __name__ == "__main__":
    sys.exit(main())
