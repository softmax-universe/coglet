#!/usr/bin/env python3
"""Real SDK Wasm/WAMR + C service admission; no native OS/provider effects.

Requires a built bundle and coglet-runtime native-engine shared library. Installs
only into a fresh scratch directory, uses normal capability/grant frames, and
verifies revocation and checksum-checked WAL reopen without editing history.
"""
import argparse
import ctypes as C
import importlib.util
import json
from pathlib import Path
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "conformance"))
from wire import encode, decode
import install_companion_acceptance as installer
from smoke_embedded_runtime import read_records


def exercise(library, bundle):
    metadata = installer.load(Path(bundle) / "bundle.json")
    args = {
        "speech.speak_chunk": {"stream": "1" * 32, "chunk": 0, "text": "Attended acceptance", "final": True},
        "speech.session_open": {"session": "2" * 32, "route": "gemini_live"},
        "speech.session_close": {"session": "2" * 32},
    }
    entries = [{"name": "speech.control", "events": ["speech.start", "speech.end"], "reads": [],
                "actions": ["speech.speak_chunk", "speech.session_open", "speech.session_close"],
                "exclusive": ["audio.mic", "audio.speaker"], "schemas": {
                    "speech.start": "https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start",
                    "speech.end": "https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-end",
                    "speech.speak_chunk": "https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk",
                    "speech.session_open": "https://coglet.dev/spec/messages/speech.schema.json#/$defs/session-open",
                    "speech.session_close": "https://coglet.dev/spec/messages/speech.schema.json#/$defs/session-close"}}]
    # Builtin session operations have a distinct entry and exclusive resources.
    session_schemas = {op: entries[0]["schemas"].pop(op) for op in ["speech.session_open", "speech.session_close"]}
    entries[0]["actions"] = ["speech.speak_chunk"]
    entries.append({"name": "speech.session", "events": [], "reads": [],
                    "actions": list(session_schemas), "exclusive": [], "schemas": session_schemas})
    for record in metadata["catalogs"]:
        cat = json.loads(record["json"])
        fixtures = json.loads((ROOT / f'spec/fixtures/{cat["namespace"]}/cases.json').read_text())
        for name, resources in cat["entries"].items():
            ops = {op: d for op, d in cat["operations"].items() if d["entry"] == name and op in installer.OPERATIONS}
            if not ops:
                continue
            entries.append({"name": name, "events": [], "reads": [], "actions": list(ops), "exclusive": resources,
                            "schemas": {op: d["input"] for op, d in ops.items()}})
            for op, d in ops.items():
                rule = d["input"].split("#")[-1]
                args[op] = next(f["value"] for f in fixtures if f["type"] == rule and f["valid"])
    assert set(args) == set(installer.OPERATIONS)
    config = {"profile": installer.PROFILE, "coglet": "coglet:" + "a" * 64, "surface": "surface:" + "b" * 64,
              "operations": installer.OPERATIONS,
              "commands": {f"acceptance {i}": {"capability": op, "args": args[op]} for i, op in enumerate(installer.OPERATIONS)}}
    with tempfile.TemporaryDirectory(prefix="companion-acceptance-", dir=__import__("os").environ.get("TMPDIR")) as temp:
        output = Path(temp) / "runtime"
        runtime = installer.install(bundle, output, output / "runtime.wal", config, installer.OPERATIONS,
                                    router_surface="surface:" + "c" * 64, mcp_surface="surface:" + "d" * 64)
        lib = C.CDLL(str(Path(library).resolve()))
        lib.coglet_runtime_configure.argtypes = [C.c_char_p, C.c_size_t]
        lib.coglet_runtime_start.argtypes = [C.c_char_p, C.c_size_t]
        lib.coglet_surface_open.argtypes = [C.c_uint32, C.POINTER(C.c_void_p)]
        lib.coglet_surface_send.argtypes = [C.c_void_p, C.c_char_p, C.c_size_t]
        lib.coglet_surface_recv.argtypes = [C.c_void_p, C.c_void_p, C.c_size_t, C.POINTER(C.c_size_t)]
        lib.coglet_surface_close.argtypes = [C.c_void_p]
        binding = (output / "binding.json").read_bytes()
        installed = (output / "runtime.json").read_bytes()
        assert lib.coglet_runtime_configure(binding, len(binding)) == 0
        assert lib.coglet_runtime_start(installed, len(installed)) == 0, "WAMR admission failed"
        link = C.c_void_p()
        assert lib.coglet_surface_open(1, C.byref(link)) == 0
        def send(kind, body, allow_denial=False):
            raw = encode({"type": kind, "body": body})
            status = lib.coglet_surface_send(link, raw, len(raw))
            assert status == 0 or (allow_denial and status == -2), (kind, status)
            return status
        def recv():
            n = C.c_size_t()
            status = lib.coglet_surface_recv(link, None, 0, C.byref(n))
            if status == 1:
                return None
            assert status == 2, status
            buf = C.create_string_buffer(n.value)
            assert lib.coglet_surface_recv(link, buf, n.value, C.byref(n)) == 0
            return decode(buf.raw[:n.value])
        send("hello", {"surface": config["surface"], "offer": {"versions": ["0.2"]}, "clock": 1000, "correlation_id": "1" * 32})
        assert recv()["type"] == "hello_reply"
        send("capabilities", {"revision": 1, "clock": 1100, "entries": entries, "correlation_id": "2" * 32})
        def grant(epoch, operations):
            send("grants", {"epoch": epoch, "entries": [{"coglet": config["coglet"], "operations": operations,
                "resources": runtime["setup"]["manifest"]["exclusive_outputs"], "expires": 100_000_000}], "correlation_id": "3" * 32})
        speech = ["speech.start", "speech.end"]
        grant(1, speech + installer.OPERATIONS)
        seq = 0
        def say(index, allow_denial=False):
            nonlocal seq
            utterance = f"{seq + 1:032x}"
            for kind in speech:
                seq += 1
                payload = {"utterance": utterance, "position_ms": 0}
                if kind == "speech.end":
                    payload.update(revision=1, text=f"acceptance {index}")
                status = send("event", {"source": config["surface"], "kind": kind, "seq": seq, "logical_time": 1200 + seq,
                               "payload": payload, "correlation_id": "4" * 32}, allow_denial=allow_denial)
                if status == -2:
                    return status
            return 0
        seen = []
        for i, op in enumerate(installer.OPERATIONS):
            say(i)
            message = recv()
            while message and message["type"] == "health":
                message = recv()
            assert message and message["type"] == "act", (op, message)
            assert message["body"]["action"]["capability"] == op
            seen.append(op)
        # The adapter revokes an operation over the supported SDK grant path.
        # The next explicit utterance cannot emit it. No WAL/runtime edits.
        grant(2, speech)
        status = say(len(installer.OPERATIONS) - 1, allow_denial=True)
        if status == 0:
            message = recv()
            while message and message["type"] == "health":
                message = recv()
            assert message is None, message
        else:
            assert status == -2  # required operation revoked: service fences
        lib.coglet_surface_close(link)
        assert lib.coglet_runtime_stop() == 0
        records = read_records(runtime["wal"])
        steps = [r for r in records if "status" in r]
        assert all(r["usage"]["compute"] > 0 for r in steps)
        assert sum(len(r["actions"]) for r in steps) == len(seen)
        assert lib.coglet_runtime_start(installed, len(installed)) == 0
        assert lib.coglet_runtime_stop() == 0
        assert len(read_records(runtime["wal"])) == len(records)
        print(json.dumps({"wasm_wamr_admitted": True, "actions": seen, "revocation_blocked_action": True,
                          "wal_checksums_and_reopen": True, "native_provider_effects": False}, indent=2))

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--library", required=True)
    p.add_argument("--bundle", required=True)
    a = p.parse_args()
    exercise(a.library, a.bundle)
