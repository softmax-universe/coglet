"""Bounded, offline JSON-file consumer of the existing planning helpers.

Run with ``python -m coglet_surface.plan_cli``; see PLAN_CLI.md. Nothing in
this module discovers files, grants operations, or calls a provider.
"""
import argparse
import json
import os
import stat
import sys

from .planning_prompt import PromptTail, StablePrompt
from .projected_planning import assemble
from .tool_deferral import (
    GrantedCatalog, History, Identity, Invocation, Limits, Request, Tool,
)

MAX_FILE_BYTES = 4194304
MAX_INPUT_BYTES = 4194304


def _refuse(*_args):
    raise ValueError("invalid input")


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            _refuse()
        result[key] = value
    return result


def _object(value, required, optional=()):
    if (type(value) is not dict or not set(required) <= value.keys()
            or value.keys() - set(required) - set(optional)):
        _refuse()
    return value


def _array(value):
    if type(value) is not list:
        _refuse()
    return value


def _time(value):
    if type(value) is not int or not 0 <= value < 2**64:
        _refuse()
    return value


def _read(path):
    # O_NONBLOCK lets us reject a FIFO without waiting for a writer. Open only
    # explicit operands, never follow paths embedded in JSON or consult stdin.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_FILE_BYTES:
            _refuse()
        raw = source.read(MAX_FILE_BYTES + 1)
    if len(raw) > MAX_FILE_BYTES:
        _refuse()
    return json.loads(raw.decode("utf-8"), object_pairs_hook=_pairs,
                      parse_constant=_refuse, parse_float=_refuse)


def _identity(value):
    return Identity(**_object(value, ("catalog_id", "revision", "sha256")))


def _catalog_options(config):
    _object(config, ("catalog", "logical_time"),
            ("previous_logical_time", "history", "request", "limits", "max_input_bytes"))
    now = _time(config["logical_time"])
    previous = config.get("previous_logical_time")
    if previous is not None:
        _time(previous)
    limits = Limits(**_object(config.get("limits", {}), (), Limits.__dataclass_fields__))
    supplied = _object(config["catalog"], ("identity", "tools"))
    identity = _identity(supplied["identity"])
    tools = []
    for value in _array(supplied["tools"]):
        _object(value, ("tool_id", "schema", "schema_sha256"), ("eligible",))
        if type(value["schema"]) is not str:
            _refuse()
        tools.append(Tool(value["tool_id"], value["schema"].encode("utf-8"),
                          value["schema_sha256"], value.get("eligible", True)))
    catalog = GrantedCatalog(identity, tuple(tools))

    # Missing fields cannot assert coverage. Validate every supplied field even
    # in an incomplete history, then let project enforce pins/window/order.
    history = _object(config.get("history", {}), (),
                      ("identity", "start", "through", "complete", "invocations"))
    complete = history.get("complete", False)
    if type(complete) is not bool:
        _refuse()
    coverage = {"identity", "start", "through", "complete", "invocations"}
    invocations = []
    for value in _array(history.get("invocations", [])):
        _object(value, ("tool_id", "logical_time"))
        invocations.append(Invocation(value["tool_id"], value["logical_time"]))
    history = History(_identity(history["identity"]) if "identity" in history else identity,
                      history.get("start", 0), history.get("through", now),
                      complete and coverage <= history.keys(), tuple(invocations))
    request = _object(config.get("request", {}), (), ("identity", "tool_ids"))
    request = Request(_identity(request["identity"]) if "identity" in request else identity,
                      tuple(_array(request.get("tool_ids", []))))
    return catalog, history, request, dict(
        logical_time=now, previous_logical_time=previous, limits=limits,
        max_input_bytes=config.get("max_input_bytes", MAX_INPUT_BYTES))


def compile_input(template, tail, config=None):
    """Return only a gateway envelope; all validation precedes publication."""
    stable = StablePrompt(**_object(template, ("identity", "instructions", "kit", "reply_schema")))
    volatile = PromptTail(**_object(tail, ("observations", "events", "goals", "program")))
    if config is not None:
        catalog, history, request, options = _catalog_options(config)
        return assemble(stable, volatile, catalog, history, request, **options).gateway_input
    gateway = stable.build(volatile)
    if sum(len(value.encode("utf-8")) for value in gateway.values()) > MAX_INPUT_BYTES:
        _refuse()
    return gateway


class _Parser(argparse.ArgumentParser):
    def error(self, message):
        # argparse's ordinary error includes user-controlled operands/paths.
        self.exit(2, "plan_cli: invalid arguments\n")


def main(argv=None):
    parser = _Parser(description="Compile explicit local planning JSON files (offline).",
                     allow_abbrev=False)
    parser.add_argument("--template", required=True)
    parser.add_argument("--tail", required=True)
    parser.add_argument("--catalog-config")
    args = parser.parse_args(argv)
    try:
        template, tail = _read(args.template), _read(args.tail)
        config = _read(args.catalog_config) if args.catalog_config is not None else None
        # A JSON null config is not the absence of the option.
        if args.catalog_config is not None and config is None:
            _refuse()
        gateway = compile_input(template, tail, config)
        encoded = (json.dumps(gateway, ensure_ascii=False, allow_nan=False,
                              separators=(",", ":")) + "\n").encode("utf-8")
    except (ValueError, TypeError, OSError, UnicodeError, RecursionError, OverflowError):
        sys.stderr.write("plan_cli: input refused\n")
        return 2
    sys.stdout.buffer.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
