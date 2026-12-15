"""Read-only reports over supplied recordings. No runtime or provider access."""

import argparse
from contextlib import nullcontext
from pathlib import Path
import sys

from . import box, calibration, composite, eval as paired, noul_screen, order
from . import compare, prefix_cache, query, replay, step, tool_overhead
from .common import InputError, format_json, regular_file, threshold


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Even unknown options can contain private paths or input fragments.
        if self.get_default("run") is cache:
            raise prefix_cache.Invalid("invalid_arguments")
        super().error(message)


def parser():
    root = Parser(prog="python3 -m tools.offline", description=__doc__)
    commands = root.add_subparsers(required=True)

    def variants(name, description):
        return commands.add_parser(name, help=description).add_subparsers(required=True)

    def add(group, name, module, run, *, text=False):
        description = (module.__doc__ or name).splitlines()[0]
        p = group.add_parser(name, description=description, help=description)
        label = "decision-" + name if name in ("eval", "composite", "order") else name
        p.set_defaults(run=run, parser=p, label=label)
        if text:
            p.add_argument("--format", choices=("json", "text"), default="json")
        return p

    decision = variants("decision", "score recorded decisions and predictions")
    p = add(decision, "box", box, boxes)
    p.add_argument("input", help="regular UTF-8 JSONL file, or - for stdin")
    p.add_argument("--confidence-threshold-millionths", type=threshold, action="append",
                   required=True, help="repeat for up to 32 supplied routing thresholds")
    p.add_argument("--iou-threshold-millionths", type=threshold, required=True)

    p = add(decision, "calibration", calibration, calibrate, text=True)
    p.add_argument("--decisions", required=True, type=Path)
    p.add_argument("--outcomes", required=True, type=Path)
    p.add_argument("--threshold-millionths", dest="thresholds", action=calibration.Thresholds,
                   type=threshold, default=(), metavar="INTEGER", help="repeat up to 32 times")
    p = add(decision, "composite", composite, weighted)
    p.add_argument("input", help="UTF-8 JSONL file, or - for stdin")
    p.add_argument("--config", required=True, help="explicit UTF-8 JSON config file")
    p = add(decision, "eval", paired, scores, text=True)
    p.add_argument("input", help="UTF-8 JSONL file, or - for stdin")
    p = add(decision, "order", order, ordering)
    p.add_argument("input", help="read-only UTF-8 JSONL recorded Choice pairs")
    p = add(decision, "noul-screen", noul_screen, screen, text=True)
    p.add_argument("--input", required=True, help="explicit local JSONL file")
    p.add_argument("--threshold", required=True, action=noul_screen.ThresholdAction,
                   help="integer millionths; repeat 1..32 times")

    cost = variants("cost", "measure step timing, prefix reuse or tool overhead")
    p = add(cost, "step", step, steps)
    p.add_argument("input", type=Path, help="raw UTF-8 JSONL v1 samples (read only)")
    p.add_argument("--json", action="store_true", help="emit a JSON report")
    p.add_argument("--expected-steps", type=step.positive_integer,
                   help="reject fewer than N measured samples; warmup does not count")
    p = add(cost, "tool-overhead", tool_overhead, overhead)
    p.add_argument("input", help="explicit normalized UTF-8 JSONL regular file")
    p.add_argument("--start", required=True, type=tool_overhead.time_arg, help="inclusive logical time")
    p.add_argument("--end", required=True, type=tool_overhead.time_arg, help="exclusive logical time")
    p = add(cost, "prefix-cache", prefix_cache, cache)
    p.add_argument("--before", required=True)
    p.add_argument("--after", required=True)
    limits(p, vars(prefix_cache.Limits()))

    p = add(commands, "replay", replay, playback)
    p.add_argument("trace", help="normalized JSONL regular file (read-only)")
    p.add_argument("--compare", action="store_true", help="compare --ceiling-a and --ceiling-b")
    for name in ("percent", "a", "b"):
        p.add_argument("--ceiling-" + name, type=int, choices=range(1, 101), metavar="1..100")

    p = add(commands, "journal-query", query, journal)
    p.add_argument("archive", help="one explicitly selected exported JSON file")
    p.add_argument("--start-step", type=int, default=0, help="inclusive (default 0)")
    p.add_argument("--end-step", type=int, help="exclusive (default archive length)")
    p.add_argument("--event-kind", help="exact event kind")
    p.add_argument("--event-source", help="exact event envelope source")
    p.add_argument("--correlation-id", help="exact event envelope correlation_id")
    p.add_argument("--contains", help="literal substring of canonical event JSON; no regex")
    p.add_argument("--count", action="store_true")
    limits(p, query.LIMITS)
    return root


def limits(p, defaults):
    for name, ceiling in defaults.items():
        p.add_argument("--max-" + name.replace("_", "-"), dest=name, type=int, default=ceiling)


def boxes(args):
    try:
        if len(args.confidence_threshold_millionths) > box.MAX_THRESHOLDS:
            raise InputError("too many confidence thresholds")
        with (nullcontext(sys.stdin.buffer) if args.input == "-" else
              regular_file(args.input, box.MAX_BYTES)) as source:
            records, basis = box.read_records(source)
        result = box.evaluate(records, basis, args.confidence_threshold_millionths,
                              args.iou_threshold_millionths)
    except (InputError, OSError):
        raise InputError("error: invalid, unreadable or over-limit input; no report produced") from None
    # Exact fractions may exceed Python's decimal output guard. Relax only after
    # bounded integer parsing and validation, and restore before returning.
    old = sys.get_int_max_str_digits() if hasattr(sys, "get_int_max_str_digits") else None
    try:
        if old is not None:
            sys.set_int_max_str_digits(0)
        return format_json(result)
    finally:
        if old is not None:
            sys.set_int_max_str_digits(old)


def calibrate(args):
    decisions = calibration.read_records(args.decisions, "decisions")
    outcomes = calibration.read_records(args.outcomes, "outcomes")
    result = calibration.build_report(decisions, outcomes, args.thresholds)
    return format_json(result, indent=2) if args.format == "json" else calibration.text_report(result)


def screen(args):
    thresholds = noul_screen.validate_thresholds(args.threshold)
    result = noul_screen.build_report(noul_screen.read_records(args.input), thresholds)
    return format_json(result) if args.format == "json" else noul_screen.render_text(result)


def input_stream(path):
    return nullcontext(sys.stdin.buffer) if path == "-" else open(path, "rb")


def weighted(args):
    with open(args.config, "rb") as source:
        config = composite.load_config(source)
    with input_stream(args.input) as source:
        return format_json(composite.evaluate(config, composite.load_records(source)), compact=False)


def scores(args):
    with input_stream(args.input) as source:
        result = paired.evaluate(paired.load_records(source))
    return format_json(result, compact=False) if args.format == "json" else paired.render_text(result) + "\n"


def ordering(args):
    with open(args.input, "rb") as source:
        return format_json(order.report(source))


def steps(args):
    try:
        with args.input.open(encoding="utf-8") as source:
            result = step.report(source, args.expected_steps)
    except (OSError, UnicodeError):
        raise step.InvalidRun("cannot read UTF-8 input") from None
    return format_json(result, compact=False) if args.json else step.render_text(result)


def overhead(args):
    try:
        return format_json(tool_overhead.report(args.input, args.start, args.end))
    except (OSError, ValueError, RecursionError, StopIteration):
        raise InputError("invalid, incomplete, inconsistent, or oversized input") from None


def cache(args):
    bounds = prefix_cache.Limits(**{k: getattr(args, k) for k in vars(prefix_cache.Limits())})
    bounds.validate()

    def analyze(path):
        with open(path, "rb") as source:
            return prefix_cache.analyze(source, bounds)

    return prefix_cache.render(prefix_cache.compare(analyze(args.before), analyze(args.after)),
                               bounds.report_bytes)


def playback(args):
    if args.compare:
        if args.ceiling_percent is not None or None in (args.ceiling_a, args.ceiling_b):
            args.parser.error("--compare requires --ceiling-a and --ceiling-b only")
        return format_json(compare.compare(args.trace, args.ceiling_a, args.ceiling_b))
    if args.ceiling_a is not None or args.ceiling_b is not None:
        args.parser.error("--ceiling-a and --ceiling-b require --compare")
    replay.replay(args.trace, args.ceiling_percent or 90, sys.stdout)


def journal(args):
    try:
        return query.query_file(args.archive, start=args.start_step, end=args.end_step,
                                kind=args.event_kind, event_source=args.event_source,
                                correlation_id=args.correlation_id, contains=args.contains,
                                count=args.count, **{k: getattr(args, k) for k in query.LIMITS})
    except (OSError, ValueError, TypeError, KeyError, RecursionError, OverflowError):
        raise InputError("refused invalid, unsupported or over-budget export/query") from None


def main(argv=None):
    try:
        # Route unknown options through the selected report’s error policy.
        args, extra = parser().parse_known_args(argv)
        if extra:
            args.parser.error("unrecognized arguments: " + " ".join(extra))
    except InputError as error:
        # Noul's threshold action rejects malformed values before opening files.
        print(f"noul-screen: {error}", file=sys.stderr)
        return 2
    except prefix_cache.Invalid:
        print("prefix-cache: invalid_arguments", file=sys.stderr)
        return 2

    try:
        output = args.run(args)
        if isinstance(output, bytes):
            sys.stdout.buffer.write(output)
        elif output is not None:
            sys.stdout.write(output)
        return 0
    except prefix_cache.Invalid as error:
        print(f"prefix-cache: {error}", file=sys.stderr)
    except step.InvalidRun as error:
        print(f"step-cost: {error}", file=sys.stderr)
        return 1
    except (OSError, ValueError, OverflowError, RecursionError) as error:
        if args.run is cache:
            message = "prefix-cache: input_or_output_error"
        elif args.run is playback:
            label = "context-compare" if args.compare else "context-replay"
            reason = str(error) if isinstance(error, replay.InvalidTrace) else "cannot read trace"
            message = f"{label}: {reason}"
        elif args.run is boxes:
            message = str(error)
        else:
            message = f"{args.label}: {error}"
        print(message, file=sys.stderr)
    return 2
