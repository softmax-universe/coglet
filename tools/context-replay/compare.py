#!/usr/bin/env python3
"""Compare two explicit ceiling policies offline on one normalized JSONL archive."""

import argparse
import hashlib
import sys

# Local schema reuse must not create __pycache__ files in an offline read-only CLI.
sys.dont_write_bytecode = True

from replay import (InvalidTrace, LABEL, MAX_RECORDS, MAX_TOKENS, Replay, canonical,
                    integer, records, require)

MAX_TOTAL = MAX_RECORDS * MAX_TOKENS


def compare(path, ceiling_a, ceiling_b):
    """Return a final report only after both policies and the entire input validate."""
    for ceiling in (ceiling_a, ceiling_b):
        integer(ceiling, 100, 1)
    policies = [Replay(ceiling_a), Replay(ceiling_b)]
    counts = [dict(preserve=0, swap=0, blocked_unknown=0) for _ in policies]
    paired_tokens = [0, 0]
    paired_requests = 0
    input_hash = hashlib.sha256()
    record_count = 0
    for line, raw, record in records(path):
        input_hash.update(raw)
        record_count = line
        try:
            decisions = [policy.step(record) for policy in policies]
        except InvalidTrace as exc:
            raise InvalidTrace("line %d: %s" % (line, exc)) from exc
        if record["event"] != "request":
            continue
        for count, decision in zip(counts, decisions):
            action = decision["decision"]
            count["swap" if action == "compact" else action] += 1
        selected = [decision["selected_input_tokens"] for decision in decisions]
        if all(value is not None for value in selected):
            paired_requests += 1
            for i, value in enumerate(selected):
                paired_tokens[i] += value
    require(all(policy.active is None for policy in policies), "unterminated run")
    # Python integers cannot wrap. Keep all totals within the schema-derived bound,
    # rather than truncating them to an implementation-specific machine word.
    for policy in policies:
        for value in (policy.original, policy.known_selected, policy.comparable_original):
            integer(value, MAX_TOTAL)
    for value in paired_tokens:
        integer(value, MAX_TOTAL)
    results = {}
    for name, policy, count in zip(("a", "b"), policies, counts):
        results[name] = {
            "ceiling_percent": policy.ceiling_percent,
            "requests": policy.requests,
            "original_input_tokens": policy.original,
            "selected_input_tokens": None if policy.blocked else policy.known_selected,
            "known_selected_input_tokens": policy.known_selected,
            "comparable_original_input_tokens": policy.comparable_original,
            "decisions": count,
        }
    return {
        "event": "comparison", "version": 1, "label": LABEL,
        "input_sha256": input_hash.hexdigest(), "records": record_count,
        "semantics": "independent_counterfactuals_on_original_requests",
        "assumptions": {
            "token_counts_expiry_summary_readiness_and_provenance": "caller_supplied",
            "policy": "pre_expiry_no_swap_inside_run",
            "provider_calls": 0,
            "provider_cache_hits": "not_observed_or_inferred",
            "provider_savings": "not_measured_or_claimed",
        },
        "policies": results,
        "paired": {
            "known_both_requests": paired_requests,
            "excluded_unknown_requests": policies[0].requests - paired_requests,
            "a_selected_input_tokens": paired_tokens[0],
            "b_selected_input_tokens": paired_tokens[1],
            "b_minus_a_input_tokens": (paired_tokens[1] - paired_tokens[0]
                                       if paired_requests else None),
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", help="normalized JSONL regular file (read-only)")
    for name in ("a", "b"):
        parser.add_argument("--ceiling-" + name, type=int, required=True,
                            choices=range(1, 101), metavar="1..100")
    args = parser.parse_args()
    try:
        report = compare(args.trace, args.ceiling_a, args.ceiling_b)
    except (InvalidTrace, OSError) as exc:
        message = str(exc) if isinstance(exc, InvalidTrace) else "cannot read trace"
        print("context-compare: " + message, file=sys.stderr)
        return 2
    sys.stdout.write(canonical(report) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
