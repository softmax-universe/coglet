"""Read-only reports over supplied recordings. No runtime or provider access."""

import argparse
import sys

from . import box, calibration, composite, eval as paired, noul_screen, order
from . import compare, narrator_reflect, prefix_cache, query, replay, step, tool_overhead
from .common import InputError, format_json


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Even unknown options can contain private paths or input fragments.
        if self.get_default("label") == "narrator-reflect":
            from .narrator_reflect import Invalid
            raise Invalid("invalid_arguments")
        if self.get_default("run") is prefix_cache.run:
            raise prefix_cache.Invalid("invalid_arguments")
        super().error(message)


def parser():
    root = Parser(prog="python3 -B -m tools.offline", description=__doc__)
    commands = root.add_subparsers(required=True)

    def variants(name, description):
        return commands.add_parser(name, help=description).add_subparsers(required=True)

    def add(group, name, module):
        description = module.__doc__.splitlines()[0]
        parser = group.add_parser(name, description=description, help=description)
        label = "decision-" + name if name in ("eval", "composite", "order") else name
        parser.set_defaults(run=module.run, parser=parser, label=label)
        module.configure(parser)

    decision = variants("decision", "score recorded decisions and predictions")
    add(decision, "box", box)
    add(decision, "calibration", calibration)
    add(decision, "composite", composite)
    add(decision, "eval", paired)
    add(decision, "order", order)
    add(decision, "noul-screen", noul_screen)
    cost = variants("cost", "measure step timing, prefix reuse or tool overhead")
    add(cost, "step", step)
    add(cost, "tool-overhead", tool_overhead)
    add(cost, "prefix-cache", prefix_cache)
    description = replay.__doc__.splitlines()[0]
    p = commands.add_parser("replay", description=description, help=description)
    p.set_defaults(run=playback, parser=p, label="context-replay")
    p.add_argument("trace", help="normalized JSONL regular file (read-only)")
    p.add_argument("--compare", action="store_true", help="compare --ceiling-a and --ceiling-b")
    for name in ("percent", "a", "b"):
        p.add_argument("--ceiling-" + name, type=int, choices=range(1, 101), metavar="1..100")

    add(commands, "journal-query", query)
    add(commands, "narrator-reflect", narrator_reflect)
    return root


def playback(args):
    if args.compare:
        if args.ceiling_percent is not None or None in (args.ceiling_a, args.ceiling_b):
            args.parser.error("--compare requires --ceiling-a and --ceiling-b only")
    elif args.ceiling_a is not None or args.ceiling_b is not None:
        args.parser.error("--ceiling-a and --ceiling-b require --compare")
    try:
        if args.compare:
            sys.stdout.write(format_json(compare.compare(args.trace, args.ceiling_a, args.ceiling_b)))
        else:
            replay.replay(args.trace, args.ceiling_percent or 90, sys.stdout)
        return 0
    except (OSError, ValueError, OverflowError, RecursionError) as error:
        label = "context-compare" if args.compare else "context-replay"
        reason = str(error) if isinstance(error, replay.InvalidTrace) else "cannot read trace"
        print(f"{label}: {reason}", file=sys.stderr)
        return 2


def main(argv=None):
    try:
        # Route unknown options through the selected report’s error policy.
        args, extra = parser().parse_known_args(argv)
        if extra:
            args.parser.error("unrecognized arguments: " + " ".join(extra))
    except narrator_reflect.Invalid:
        print("narrator-reflect: invalid_arguments", file=sys.stderr)
        return 2
    except InputError as error:
        # Noul's threshold action rejects malformed values before opening files.
        print(f"noul-screen: {error}", file=sys.stderr)
        return 2
    except prefix_cache.Invalid:
        print("prefix-cache: invalid_arguments", file=sys.stderr)
        return 2

    try:
        return args.run(args)
    except (OSError, ValueError, OverflowError, RecursionError) as error:
        print(f"{args.label}: {error}", file=sys.stderr)
        return 2
