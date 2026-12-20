"""Bounded offline report of a caller-recorded tool-deferral projection.

Reads one caller-exported recording and runs the existing pure
``tool_deferral.project``. Byte accounting only: never tokens, cache hits, cost
or latency. No grants are inferred and no prompt, provider or catalog changes.
"""

from hashlib import sha256
import json
import os
import stat
import sys

from .tool_deferral import (
    GrantedCatalog, History, Identity, Invocation, Limits, Request, Tool, project,
)

MAX_INPUT_BYTES = 8_388_608
MAX_OUTPUT_BYTES = 524_288
BASIS = "encoded_utf8_json_bytes_not_tokens"

HELP = "usage: python -m coglet_surface.tool_deferral_cli RECORDING.json\n"
ERROR = "tool deferral: invalid or over-limit recording\n"

_LIMITS = Limits()
_TOP = {"catalog", "history", "request", "logical_time", "previous_logical_time"}
_IDENTITY = {"catalog_id", "revision", "sha256"}


class InvalidRecording(ValueError):
    """Payload-free refusal."""


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InvalidRecording()
        result[key] = value
    return result


def _constant(_value):
    raise InvalidRecording()


def _float(_value):
    raise InvalidRecording()


def _read(path):
    """Read a regular file with at most MAX_INPUT_BYTES plus one sentinel byte."""
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb", buffering=0) as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise InvalidRecording()
        chunks = []
        total = 0
        while True:
            chunk = source.read(min(65_536, MAX_INPUT_BYTES - total + 1))
            if not chunk:
                break
            total += len(chunk)
            if total > MAX_INPUT_BYTES:
                raise InvalidRecording()
            chunks.append(chunk)
    return b"".join(chunks)


def _dict(value, required, optional=()):
    if type(value) is not dict:
        raise InvalidRecording()
    keys = value.keys()
    if not required <= keys or keys - required - set(optional):
        raise InvalidRecording()
    return value


def _list(value, limit):
    if type(value) is not list or len(value) > limit:
        raise InvalidRecording()
    return value


def _identity(value):
    value = _dict(value, _IDENTITY)
    return Identity(value["catalog_id"], value["revision"], value["sha256"])


def _tool(value):
    value = _dict(value, {"tool_id", "schema", "eligible"}, {"schema_sha256"})
    schema = value["schema"]
    if type(schema) is not str:
        raise InvalidRecording()
    raw = schema.encode("utf-8")  # Refuses lone surrogates; never normalizes.
    digest = sha256(raw).hexdigest()
    # The digest is always computed from bytes; a supplied pin must match it.
    if "schema_sha256" in value and value["schema_sha256"] != digest:
        raise InvalidRecording()
    return Tool(value["tool_id"], raw, digest, value["eligible"])


def _parse(raw):
    doc = _dict(json.loads(raw.decode("utf-8"), object_pairs_hook=_object,
                           parse_constant=_constant, parse_float=_float), _TOP)
    cat = _dict(doc["catalog"], {"identity", "tools"})
    pin = _identity(cat["identity"])
    tools = tuple(_tool(t) for t in _list(cat["tools"], _LIMITS.max_tools))
    catalog = GrantedCatalog.from_tools(pin.catalog_id, pin.revision, tools)
    if catalog.identity != pin:  # Supplied pin must equal the computed one.
        raise InvalidRecording()
    hist = _dict(doc["history"], {"identity", "start", "through", "complete", "invocations"})
    invocations = tuple(
        Invocation(e["tool_id"], e["logical_time"]) for e in (
            _dict(e, {"tool_id", "logical_time"})
            for e in _list(hist["invocations"], _LIMITS.max_invocations)))
    history = History(_identity(hist["identity"]), hist["start"], hist["through"],
                      hist["complete"], invocations)
    req = _dict(doc["request"], {"identity", "tool_ids"})
    request = Request(_identity(req["identity"]),
                      tuple(_list(req["tool_ids"], _LIMITS.max_requested)))
    return catalog, history, request, doc["logical_time"], doc["previous_logical_time"]


def _json(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def _entry_bytes(tool_id, schema):
    entry = {"name": tool_id} if schema is None else {"name": tool_id, "schema": schema.decode("utf-8")}
    return len(_json(entry).encode("utf-8"))


def _reason(tool, history, used, requested):
    if tool.tool_id in used:
        return "used"
    if tool.tool_id in requested:
        return "requested"
    if not tool.eligible:
        return "ineligible"
    return "unused_complete_history" if history.complete else "history_incomplete"


def report(path: str) -> bytes:
    """Return the full buffered report or refuse without emitting anything."""
    catalog, history, request, logical_time, previous = _parse(_read(path))
    result = project(catalog, history, request, logical_time=logical_time,
                     previous_logical_time=previous, limits=_LIMITS)
    used = {e.tool_id for e in history.invocations}
    requested = set(request.tool_ids)
    rows, full_sum, projected_sum = [], 0, 0
    for tool, entry in zip(catalog.tools, result.entries):
        full_bytes = _entry_bytes(tool.tool_id, tool.schema)
        projected_bytes = _entry_bytes(entry.tool_id, entry.schema)
        full_sum += full_bytes
        projected_sum += projected_bytes
        rows.append({"tool_id": tool.tool_id, "full_entry_bytes": full_bytes,
                     "projected_entry_bytes": projected_bytes,
                     "reason": _reason(tool, history, used, requested)})
    framing = 2 + max(len(rows) - 1, 0)  # "[", "]" and comma separators.
    if (full_sum + framing != result.full_encoded_bytes
            or projected_sum + framing != result.projected_encoded_bytes):
        raise InvalidRecording()  # Attribution must reconcile exactly.
    out = {
        "basis": BASIS,
        "catalog_revision": catalog.identity.revision,
        "catalog_sha256": catalog.identity.sha256,
        "logical_time": result.logical_time,
        "history_complete": history.complete,
        "full_tools": [e.tool_id for e in result.entries if e.schema is not None],
        "deferred_tools": [e.tool_id for e in result.entries if e.schema is None],
        "full_encoded_bytes": result.full_encoded_bytes,
        "projected_encoded_bytes": result.projected_encoded_bytes,
        "omitted_encoded_bytes": result.omitted_encoded_bytes,
        "framing_bytes": framing,
        "tools": rows,
    }
    line = (json.dumps(out, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii")
    if len(line) > MAX_OUTPUT_BYTES:
        raise InvalidRecording()
    return line


def main() -> int:
    args = sys.argv[1:]
    if args == ["--help"]:
        sys.stdout.write(HELP)
        return 0
    if len(args) != 1 or args[0].startswith("-"):
        sys.stderr.write(ERROR)
        return 2
    try:
        output = report(args[0])
    except (OSError, ValueError, TypeError, KeyError, RecursionError, OverflowError):
        sys.stderr.write(ERROR)
        return 2
    sys.stdout.buffer.write(output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
