"""ADR message-shape checks only; no socket or deployment implementation."""
import copy
import json
import sys
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry, Resource

ROOT = Path(__file__).resolve().parents[3]
SCHEMA = Path(__file__).with_name("operator.schema.json")
paths = [SCHEMA, ROOT / "spec/messages/common.schema.json", ROOT / "spec/messages/hub.schema.json"]
registry = Registry()
for path in paths:
    schema = json.loads(path.read_text())
    Draft202012Validator.check_schema(schema)
    registry = registry.with_resource(schema["$id"], Resource.from_contents(schema))
validator = Draft202012Validator(json.loads(SCHEMA.read_text()), registry=registry)
count = {"valid": 0, "invalid": 0}


def check(value, valid):
    errors = list(validator.iter_errors(value))
    assert bool(errors) != valid, (value, [e.message for e in errors])
    count["valid" if valid else "invalid"] += 1


ID = "a" * 32
NODE = "b" * 64
TARGET = "coglet:" + "c" * 64
error = {"code": "conflict", "message": "changed intent", "retryable": False, "details": {}}
grant = {"peer": NODE, "method": "hub.start", "target": TARGET, "generation": 1, "expires_unix_s": 1900000000}
build = {"device": NODE, "target": TARGET, "source_tree": "d" * 64, "build_profile": "locked", "delegation_id": "initial"}
lifecycle = {"device": NODE, "target": TARGET}
memory_source = {"source": "synthetic", "target": TARGET, "owner": "owner", "scope": "scope", "generation": 18446744073709551615}
memory_grant = {"source": memory_source, "actor": TARGET, "purpose": {"kind": "query"}, "generation": 18446744073709551615, "expires_unix_s": 18446744073709551615}
params = {
    "deploy": build, "push": build, "stop": lifecycle, "status": lifecycle,
    "grant.provision": grant,
    "memory.source.bind": memory_source,
    "memory.grant.provision": memory_grant,
    "memory.grant.revoke": {**memory_grant, "expires_unix_s": 0},
    "grant.revoke": {k: v for k, v in grant.items() if k != "expires_unix_s"},
    "enrollment.window": {"duration_ms": 30000},
    "enrollment.invite": {"window_id": ID, "expected_device": NODE, "secret_sha256": "e" * 64, "ttl_ms": 1000, "grants": [grant]},
    "device.dispatch": {"peer": NODE, "command": "audio.play", "args": {}},
    "device.list": {},
    "peer.policy.set": {"peer": NODE, "role": "pod", "node_id": "echo-1", "browser_allowed": False},
    "private_row.get": {"store": "mail", "id": "m-1"},
    "private_row.put": {"store": "mail", "id": "m-1", "value": "{}"},
}
if "--memory-only" in sys.argv:
    # Explicit finite new-operation gate, NOT the historical full ADR-0018 gate.
    params = {op: value for op, value in params.items() if op.startswith("memory.")}
for op, value in params.items():
    request = {"version": "local-1", "operation_id": ID, "op": op, "timeout_ms": 1000, "params": value}
    check(request, True)
    for field, replacement in [("actor", TARGET), ("op", "hub.deploy"), ("operation_id", ID + "\n"), ("params", {"unexpected": True} if op == "device.list" else {}), ("timeout_ms", 0)]:
        bad = copy.deepcopy(request)
        bad[field] = replacement
        check(bad, False)
    bad = copy.deepcopy(request)
    bad["params"]["unknown"] = True
    check(bad, False)
    for field in value:
        bad = copy.deepcopy(request)
        bad["params"].pop(field)
        check(bad, False)
    for state in ["queued", "applied", "cancelled", "failed"]:
        receipt = {"operation_id": ID, "state": state, "step": 1 if state == "applied" else None, "error": error if state == "failed" else None}
        result = None
        if state == "applied":
            if op == "status":
                result = {"state": "stopped", "live_tree": None, "generation": 0, "step": 0, "pending": 0, "error": None}
            elif op in ["enrollment.window", "enrollment.invite"]:
                result = ID
            elif op == "device.dispatch":
                result = {"ok": True, "data": {}}
            elif op == "device.list":
                result = {"devices": [{"peer": NODE}]}
            elif op == "peer.policy.set":
                result = {"peer": NODE}
            elif op == "private_row.get":
                result = {"value": "{}"}
            elif op == "private_row.put":
                result = {"ok": True}
        response = {"version": "local-1", "operation_id": ID, "op": op, "receipt": receipt, "result": result, "error": None}
        check(response, True)
        if op == "device.dispatch":
            continue
        bad = copy.deepcopy(response)
        bad["result"] = {"unrecognized": True}
        check(bad, False)
        bad = copy.deepcopy(response)
        bad["receipt"]["step"] = -1
        check(bad, False)
    check({"version": "local-1", "operation_id": ID, "op": op, "receipt": None, "result": None, "error": error}, True)
if "--memory-only" not in sys.argv:
    for op in ["deploy", "push"]:
        request = {"version": "local-1", "operation_id": ID, "op": op, "timeout_ms": 1000, "params": copy.deepcopy(build)}
        for digest in ["d" * 40, "D" * 64, "d" * 64 + "\n", "d" * 63]:
            bad = copy.deepcopy(request)
            bad["params"]["source_tree"] = digest
            check(bad, False)
        bad = copy.deepcopy(request)
        bad["params"]["source_commit"] = bad["params"].pop("source_tree")
        check(bad, False)

    status = {"version": "local-1", "operation_id": ID, "op": "status", "receipt": {"operation_id": ID, "state": "applied", "step": 1, "error": None}, "result": {"state": "running", "live_tree": "f" * 64, "generation": 1, "step": 0, "pending": 0, "error": None}, "error": None}
    check(status, True)
    for field, replacement in [("live_tree", "f" * 40), ("live_tree", "f" * 64 + "\n"), ("generation", -1)]:
        bad = copy.deepcopy(status)
        bad["result"][field] = replacement
        check(bad, False)
    for field in ["live_tree", "generation"]:
        bad = copy.deepcopy(status)
        bad["result"].pop(field)
        check(bad, False)
    bad = copy.deepcopy(status)
    bad["result"]["live_commit"] = bad["result"].pop("live_tree")
    check(bad, False)
    for op, key, val in [("manage.read", "read", {"path": "/logs/out.jsonl", "offset": 0, "limit": 16}), ("manage.tail_log", "tail", {"from_offset": 7})]:
        request = {"version": "local-2", "operation_id": ID, "op": op, "timeout_ms": 1000, "params": {"device": NODE, "target": TARGET, key: val}}
        check(request, True)
        for field, replacement in [("actor", TARGET), ("op", "manage.patch"), ("version", "local-1"), ("timeout_ms", 0)]:
            bad = copy.deepcopy(request)
            bad[field] = replacement
            check(bad, False)
        for extra in ["actor", "ticket", "delegation_id"]:
            bad = copy.deepcopy(request)
            bad["params"][extra] = "x"
            check(bad, False)
        bad = copy.deepcopy(request)
        bad["params"][key]["unknown"] = 1
        check(bad, False)
        swapped = copy.deepcopy(request)
        swapped["params"] = {"device": NODE, "target": TARGET, ("tail" if key == "read" else "read"): val}
        check(swapped, False)
    read_result = {"step": 1, "snapshot_hash": "f" * 64, "text": "hi", "next_offset": 2, "eof": True}
    tail_result = {"hex": "6869", "next_offset": 9}
    applied = {"operation_id": ID, "state": "applied", "step": 1, "error": None}
    for op, good, wrong in [("manage.read", read_result, tail_result), ("manage.tail_log", tail_result, read_result)]:
        response = {"version": "local-2", "operation_id": ID, "op": op, "receipt": applied, "result": good, "error": None}
        check(response, True)
        for bad_result in [wrong, None, {**good, "extra": 1}]:
            bad = copy.deepcopy(response)
            bad["result"] = bad_result
            check(bad, False)
        queued = copy.deepcopy(response)
        queued["receipt"] = {"operation_id": ID, "state": "queued", "step": None, "error": None}
        queued["result"] = None
        check(queued, True)
        queued["result"] = good
        check(queued, False)
        check({"version": "local-2", "operation_id": ID, "op": op, "receipt": None, "result": None, "error": error}, True)
    for bad_hex in ["6869".upper() + "AB", "686", "6869\n"]:
        check({"version": "local-2", "operation_id": ID, "op": "manage.tail_log", "receipt": applied, "result": {"hex": bad_hex, "next_offset": 9}, "error": None}, False)
if "--memory-only" not in sys.argv:
    applied = {"operation_id": ID, "state": "applied", "step": 1, "error": None}
    message = {"network": "phone", "conversation_id": "c1", "message_id": "m-1", "sender_id": "bot", "text": "hi", "received_ms": 1}
    received = {"receipts": [{"request_id": ID, "delivered": True, "message_id": "m-1"}], "messages": [message]}
    for op, value, good, wrong in [
        ("conversation.send", {"kind": "messaging.chat_send", "payload": {}}, None, received),
        ("conversation.reply.get", {"request_id": ID}, received, None),
    ]:
        request = {"version": "local-3", "operation_id": ID, "op": op, "timeout_ms": 1000, "params": value}
        check(request, True)
        for field, replacement in [("op", "conversation.map"), ("version", "local-1"), ("timeout_ms", 0), ("actor", TARGET)]:
            bad = copy.deepcopy(request)
            bad[field] = replacement
            check(bad, False)
        for extra in ["source", "owner", "actor", "uid"]:
            bad = copy.deepcopy(request)
            bad["params"][extra] = "x"
            check(bad, False)
        response = {"version": "local-3", "operation_id": ID, "op": op, "receipt": applied, "result": good, "error": None}
        check(response, True)
        bad = copy.deepcopy(response)
        bad["result"] = wrong
        check(bad, False)
        check({"version": "local-3", "operation_id": ID, "op": op, "receipt": None, "result": None, "error": error}, True)
    check({"version": "local-3", "operation_id": ID, "op": "conversation.send", "timeout_ms": 1000, "params": {"kind": "messaging.chat_receipt", "payload": {}}}, False)
    check({"version": "local-3", "operation_id": ID, "op": "conversation.reply.get", "receipt": applied, "result": {**received, "receipts": received["receipts"] * 2}, "error": None}, False)
    for wrong in [{"receipts": []}, {**received, "messages": [message] * 2}, {**received, "messages": [{**message, "extra": 1}]}]:
        check({"version": "local-3", "operation_id": ID, "op": "conversation.reply.get", "receipt": applied, "result": wrong, "error": None}, False)
scope = "ADR-0048 memory-only schema" if "--memory-only" in sys.argv else "ADR-0018 schema (ADR-0031/0035 identities)"
print(f"{scope}: {count['valid']} valid and {count['invalid']} invalid controls passed")
