"""Bounded offline consumer of the public Python attention API; see attention-replay.md."""
import argparse
from dataclasses import asdict, is_dataclass
import io
import json
from pathlib import Path
import sys

# Same source-checkout import pattern as other repository SDK consumers.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk/surface-python"))
from coglet_surface.attention_context import Attention, AttentionRefused, Fragment, Limits

MAX_INPUT_BYTES = 1_048_576
MAX_LINE_BYTES = 65_536
MAX_ROWS = 256  # includes configuration
MAX_OUTPUT_BYTES = 8_388_608
U64 = (1 << 64) - 1


class InputError(ValueError):
    """Invalid recording, unexpected transition outcome, or resource refusal."""


def fields(value, names):
    if type(value) is not dict or set(value) != set(names):
        raise InputError("missing or unknown fields")


def integer(value, low=0, high=U64):
    if type(value) is not int or not low <= value <= high:
        raise InputError("integer outside permitted range")
    return value


def text(value, maximum):
    if type(value) is not str or not 1 <= len(value.encode("utf-8")) <= maximum:
        raise InputError("text outside permitted UTF-8 byte range")
    return value


def fragment(value):
    fields(value, ("text", "tokens"))
    return Fragment(text(value["text"], 8192), integer(value["tokens"], 1, 8192))


def pairs(items):
    result = {}
    for key, value in items:
        if key in result:
            raise InputError("duplicate JSON key")
        result[key] = value
    return result


def number(token):
    if len(token.lstrip("-")) > 20:
        raise InputError("integer token exceeds 20 digits")
    return integer(int(token))


def no_float(_):
    raise InputError("only unsigned integer JSON numbers are accepted")


def rows(source):
    total = count = 0
    while True:
        # Read at most one sentinel byte past either budget, before JSON allocation.
        raw = source.readline(min(MAX_LINE_BYTES, MAX_INPUT_BYTES - total) + 1)
        if not raw:
            break
        total += len(raw)
        count += 1
        if total > MAX_INPUT_BYTES or len(raw) > MAX_LINE_BYTES or count > MAX_ROWS:
            raise InputError("input byte, line, or row limit exceeded")
        if not raw.endswith(b"\n"):
            raise InputError("truncated JSONL: final LF required")
        yield json.loads(raw.decode("utf-8"), object_pairs_hook=pairs,
                         parse_int=number, parse_float=no_float, parse_constant=no_float)


def execute(attention, row):
    if type(row) is not dict or type(row.get("op")) is not str:
        raise InputError("operation must be an object with op")
    op = row["op"]
    extras = {"event": ("fragment", "completed"), "begin": (),
              "complete": ("generation", "fragment"),
              "acknowledge": ("oldest_generation", "replacement_generation", "persisted"),
              "render": ()}
    if op not in extras:
        raise InputError("unknown operation")
    fields(row, ("op", "now", "expect") + extras[op])
    now = integer(row["now"])
    if type(row["expect"]) is not str or row["expect"] not in ("ok", "refused"):
        raise InputError("expect must be ok or refused")
    # Structural/type errors are never expected SDK refusals.
    args = {}
    if "fragment" in row:
        args["fragment"] = fragment(row["fragment"])
    for name in ("generation", "oldest_generation", "replacement_generation"):
        if name in row:
            args[name] = integer(row[name], 1)
    for name in ("completed", "persisted"):
        if name in row:
            if type(row[name]) is not bool:
                raise InputError("completed/persisted must be boolean")
            args[name] = row[name]
    before = attention.state_bytes()
    methods = {"event": attention.event, "begin": attention.begin,
               "complete": attention.complete, "acknowledge": attention.acknowledge,
               "render": attention.prompt}
    try:
        result = methods[op](now, **args)
    except AttentionRefused:
        if row["expect"] != "refused" or attention.state_bytes() != before:
            raise InputError("unexpected or non-atomic SDK refusal") from None
        return {"status": "refused", "result": None}
    if row["expect"] != "ok":
        raise InputError("expected refusal but SDK accepted operation")
    return {"status": "ok", "result": asdict(result) if is_dataclass(result) else result}


def replay(source):
    recording = iter(rows(source))
    config = next(recording, None)
    fields(config, ("op", "limits", "system", "presence", "provenance"))
    if config["op"] != "configure":
        raise InputError("first row must configure")
    fields(config["limits"], Limits.__dataclass_fields__)
    limits = Limits(**config["limits"])
    provenance = config["provenance"]
    if provenance is not None:
        text(provenance, 256)
    attention = Attention(limits, fragment(config["system"]), fragment(config["presence"]))
    output = io.BytesIO()
    encoder = json.JSONEncoder(ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    for step, row in enumerate(recording, 1):
        observed = execute(attention, row)
        observed.update(step=step, op=row["op"], provenance=provenance,
                        snapshot=asdict(attention.snapshot),
                        rollover=asdict(attention.rollover) if attention.rollover else None)
        # iterencode bounds each temporary chunk by the SDK's finite strings;
        # never build the full report or an unbounded serialized row first.
        for chunk in encoder.iterencode(observed):
            encoded = chunk.encode("utf-8")
            if output.tell() + len(encoded) + 1 > MAX_OUTPUT_BYTES:
                raise InputError("output byte limit exceeded")
            output.write(encoded)
        output.write(b"\n")
    return output.getvalue()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recording", help="JSONL file, or - for stdin")
    args = parser.parse_args(argv)
    try:
        if args.recording == "-":
            output = replay(sys.stdin.buffer)
        else:
            with open(args.recording, "rb") as source:
                output = replay(source)
    except (OSError, ValueError, TypeError, RecursionError) as exc:
        # Do not echo caller text, paths, or potentially huge parser diagnostics.
        print("attention-replay: recording refused (" + type(exc).__name__ + ")", file=sys.stderr)
        return 2
    sys.stdout.buffer.write(output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
