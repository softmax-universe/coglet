#!/usr/bin/env python3
"""Compile and install the model-free speech guest and trusted embedding JSON.

No fixture host actions, guest_script or canned event responses are installed.
The output is operator-owned configuration, not a surface wire message or signed
hub publication. Run from a source checkout with Rust wasm32-wasip1 installed.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid
import re

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "conformance"))
from wire import encode  # release-pinned deterministic CBOR profile

COGLET = "coglet:" + "a" * 64
SURFACE = "surface:" + "b" * 64
COMPUTE_MODE = "wamr-2.4.3-fast-cumulative-v1"


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def run(command, **kwargs):
    subprocess.run(command, cwd=ROOT, check=True, **kwargs)


WORK_GRANTS = frozenset({"intent.request", "intent.cancel", "intent.report"})


def prepare_face_work(path, *, coglet, surface, grants):
    """Validate an explicit operator mapping; never discover/fabricate actors.

    Produces provisioning bytes only, NOT an installed router or executor. The
    single-binding Mac helper currently refuses this setup before native start.
    """
    def identity(value, prefixes):
        return isinstance(value, str) and any(re.fullmatch(re.escape(p) + r"[0-9a-f]{64}", value) for p in prefixes)

    def closed_pairs(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError("duplicate Face work configuration field")
            result[key] = value
        return result

    raw = Path(path).read_bytes()
    if len(raw) > 2048:
        raise ValueError("Face work configuration exceeds 2048 bytes")
    config = json.loads(raw, object_pairs_hook=closed_pairs)
    if not isinstance(config, dict) or set(config) != {"catalog_sha256", "speech_source", "router_source", "executor", "timeout_us"}:
        raise ValueError("Face work requires the exact closed configuration schema")
    catalog = (ROOT / "spec/catalogs/intent.catalog.v1.json").read_bytes()
    pin = (ROOT / "spec/catalogs/intent.catalog.v1.sha256").read_text().strip()
    if digest(catalog) != pin or config["catalog_sha256"] != pin:
        raise ValueError("Face work catalog pin mismatch")
    if not identity(coglet, ["coglet:"]) or not identity(surface, ["surface:"]):
        raise ValueError("Face work requires explicit installed coglet and surface identities")
    if config["speech_source"] != surface or not identity(config["router_source"], ["surface:", "hub:"]) or config["router_source"] == surface:
        raise ValueError("Face work needs distinct authenticated speech and router sources")
    if not identity(config["executor"], ["coglet:"]) or config["executor"] == coglet:
        raise ValueError("Face work needs a distinct exact executor actor")
    timeout = config["timeout_us"]
    if type(timeout) is not int or not 0 < timeout <= 30_000_000:
        raise ValueError("Face work timeout must be an integer in 1...30000000")
    if len(grants) != len(WORK_GRANTS) or set(grants) != WORK_GRANTS:
        raise ValueError("Face work requires explicit intent.request, intent.cancel and intent.report grants")
    return raw, {"json": catalog.decode(), "sha256": pin}


def install(output, wal, trap=False, realtime_route=None, *, work_config=None, work_grants=(), coglet=None, surface=None):
    if realtime_route not in (None, "openai_realtime", "gemini_live"):
        raise ValueError("unsupported realtime route")
    if trap and realtime_route:
        raise ValueError("trap-injection is a local echo test only")
    work = None
    if work_config is not None:
        if trap or realtime_route is None:
            raise ValueError("Face work requires an explicit realtime route and the Face guest")
        work = prepare_face_work(work_config, coglet=coglet, surface=surface, grants=work_grants)
    elif work_grants or coglet is not None or surface is not None:
        raise ValueError("work grants and identities require --work-config")
    installed_coglet, installed_surface = (coglet, surface) if work else (COGLET, SURFACE)
    output = Path(output).resolve()
    wal = Path(wal)
    if not wal.is_absolute():
        raise ValueError("--wal must be an absolute installed writable path")
    # A new trace seed must not be silently installed over a live runtime's WAL.
    if wal.exists() or (output / "runtime.json").exists():
        raise ValueError("refusing to replace existing runtime configuration or WAL")
    output.mkdir(parents=True, exist_ok=True)
    output.chmod(0o700)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target" / ("speech-echo-trap" if trap else "face-app"))).resolve()
    manifest = ROOT / ("coglets/speech-echo/Cargo.toml" if trap else "coglets/face/Cargo.toml")
    command = ["cargo", "rustc", "--manifest-path", str(manifest), "--target", "wasm32-wasip1",
               "--release", "--lib", "--locked"]
    if trap:
        command += ["--features", "trap-injection"]
    command += ["--", "-C", "link-arg=--max-memory=16777216"]
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    run(command, env=env)
    artifact = "coglet_speech_echo.wasm" if trap else "coglet_face.wasm"
    raw = (target / "wasm32-wasip1/release" / artifact).read_bytes()
    guest = output / "step.wasm"
    guest.write_bytes(raw)
    qualify_bin = os.environ.get("COGLET_QUALIFY_APPLE_GUEST")
    if qualify_bin:
        run([qualify_bin, str(guest)])
    else:
        run(["cargo", "run", "--quiet", "--locked", "-p", "coglet-runtime", "--features", "native-engine", "--example", "qualify_apple_guest", "--", str(guest)], env=env)
    wasm = guest.read_bytes()
    if not wasm.startswith(b"\0asm\x01\0\0\0"):
        raise ValueError("compiler output is not core Wasm")
    source_commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    recipe = json.dumps(command, separators=(",", ":")).encode()
    provenance = {
        "version": "0.1", "source_commit": source_commit,
        "original_sha256": digest(raw), "rewritten_sha256": digest(wasm),
        "recipe_sha256": digest(recipe),
        "policy_sha256": digest((ROOT / "docs/adr/0003-determinism-rules.md").read_bytes()),
        "transform_sha256": digest((ROOT / "spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs").read_bytes()),
    }
    budgets = {"compute": 100_000_000, "compute_mode": COMPUTE_MODE, "memory_pages": 256,
               "wall_time_us": 5_000_000, "max_events": 16, "host_bytes": 1_000_000}
    manifest_value = {"version": "1.0", "id": installed_coglet, "subscriptions": ["speech.end"],
                      "required_capabilities": ["speech.speak_chunk"],
                      "exclusive_outputs": ["audio.mic", "audio.speaker"], "budgets": budgets}
    if not trap:
        manifest_value["subscriptions"] = ["speech.start", "speech.partial", "speech.end", "speech.barge_in", "action.outcome"]
    if realtime_route:
        manifest_value["subscriptions"] += ["speech.position", "speech.work_intent", "speech.work_done"]
        manifest_value["required_capabilities"] += ["speech.session_open", "speech.session_close", "speech.work_result", "speech.work_state"]
    if work:
        manifest_value["subscriptions"] += ["intent.report"]
        manifest_value["required_capabilities"] += ["intent.request", "intent.cancel"]
    setup = {"manifest": manifest_value,
             "initial_files": {"/code/bin/step.wasm": wasm.hex(),
                               "/code/build/provenance.cbor": encode(provenance).hex()},
             "initial_effect_ids": {"actions": [], "timers": [], "llm_requests": []},
             "initial_actions": [], "initial_timers": [], "initial_llm_requests": [], "initial_inbox_wakes": []}
    if not trap:
        setup["initial_files"]["/code/face/identity.json"] = json.dumps({"coglet": installed_coglet}).encode().hex()
    if realtime_route:
        setup["initial_files"]["/code/face/realtime.json"] = json.dumps({"route": realtime_route}).encode().hex()
    runtime = {"wal": str(wal), "setup": setup,
               "native_schedule": {"trace_id": uuid.uuid4().hex, "seed": int.from_bytes(os.urandom(8), "big"),
                                   "runtime_bytes": 33_554_432, "stack_bytes": 262_144}}
    if work:
        setup["initial_files"]["/code/face/work.json"] = work[0].hex()
        runtime["trusted_extension_catalog"] = work[1]
    binding = {"surface": installed_surface, "permitted_coglets": [installed_coglet]}
    for name, value in [("binding.json", binding), ("runtime.json", runtime), ("build.json", provenance)]:
        path = output / name
        path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
        path.chmod(0o600)
    surface = output / "surface"
    surface.mkdir(mode=0o700)
    ledger = surface / "ledger.cbor"
    with ledger.open("xb") as file:
        file.write(encode({}))
        file.flush()
        os.fsync(file.fileno())
    ledger.chmod(0o600)
    for directory in [surface, output]:
        fd = os.open(directory, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    print(json.dumps({"binding": str(output / "binding.json"), "runtime": str(output / "runtime.json"),
                      "wasm": str(guest), "trap_injection": trap}))
    return binding, runtime


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    parser.add_argument("--wal", required=True, type=Path)
    parser.add_argument("--trap-injection", action="store_true", help="TEST ONLY: compile guest unreachable on speech.end")
    parser.add_argument("--realtime-route", choices=["openai_realtime", "gemini_live"],
                        help="Explicit provider preset; requires matching app preference and hub authorization")
    parser.add_argument("--work-config", type=Path,
                        help="Explicit Face mapping; provisioning only, current single-binding helper refuses activation")
    parser.add_argument("--work-grant", action="append", default=[], choices=sorted(WORK_GRANTS))
    parser.add_argument("--coglet-id", help="Exact installed Face actor (required with --work-config)")
    parser.add_argument("--surface-id", help="Exact authenticated speech surface (required with --work-config)")
    args = parser.parse_args()
    install(args.output_dir, args.wal, args.trap_injection, args.realtime_route,
            work_config=args.work_config, work_grants=args.work_grant, coglet=args.coglet_id, surface=args.surface_id)


if __name__ == "__main__":
    main()
