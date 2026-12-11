#!/usr/bin/env python3
"""Provision Softmax.app for the Steel-Thread Part 2 live companion loop.

Installs operator-owned configuration for:
- `coglets/face` (`coglet:<pubkey>` Ed25519 identity + R3-rewritten Wasm)
- `surface-0.2` dual bindings (`binding.json` speech surface + `router_binding.json` work router surface)
- Pinned extension catalogs (`intent`, `screen`, `overlay`)
- Local `hub_state/` identity and bilateral peering + `WorkLink` (`coglet-hub pin-work`)
- `work_router.json` pointing to the hosted `coglet-hub` endpoint

Refuses to overwrite an existing `runtime.json` or WAL. Never logs private keys.

--receiver-clock-offset is required: receiver logical microseconds minus Face
logical microseconds, established by a trusted paired runtime sample for the
same lifetime. It may be negative; zero is valid only when explicitly measured.
This installer does not discover that mapping or authorize a new live fixture.
A same-host runtime/continuous-clock sample is not a cross-host mapping. Never
substitute wall time, WAL runtime.time, or host uptime. An existing entered
runtime cannot be repaired by rewriting its offset, epoch, IDs or WAL; preserve
it for original-receipt recovery. See docs/peering-ingress.md.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import stat
import sys
import uuid

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "conformance"))
from wire import encode  # noqa: E402

_SPEECH_ECHO_SPEC = importlib.util.spec_from_file_location(
    "install_speech_echo", Path(__file__).with_name("install_speech_echo.py")
)
assert _SPEECH_ECHO_SPEC is not None and _SPEECH_ECHO_SPEC.loader is not None
speech_echo = importlib.util.module_from_spec(_SPEECH_ECHO_SPEC)
_SPEECH_ECHO_SPEC.loader.exec_module(speech_echo)


def _ensure_private_directory(path: Path) -> None:
    try:
        path.mkdir(mode=0o700)
    except FileExistsError:
        pass
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        info = os.fstat(fd)
        if info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise ValueError(f"expected an owned private directory: {path}")
    finally:
        os.close(fd)


def _prepare_runtime_directory(path: Path) -> None:
    parent = path.parent
    if parent.name.casefold() == "softmax":
        parent.parent.mkdir(parents=True, exist_ok=True)
        _ensure_private_directory(parent)
    else:
        parent.mkdir(parents=True, exist_ok=True)
    _ensure_private_directory(path)


def _hex_re(s, length):
    return isinstance(s, str) and re.fullmatch(rf"[0-9a-f]{{{length}}}", s) is not None


def _prefixed_hex(s, prefix):
    return isinstance(s, str) and s.startswith(prefix) and _hex_re(s[len(prefix):], 64)


def _read_catalog(json_path, sha_path):
    raw = json_path.read_bytes()
    pin = sha_path.read_text(encoding="utf-8").strip()
    if speech_echo.digest(raw) != pin:
        raise ValueError(f"catalog pin mismatch for {json_path.name}")
    return {"json": raw.decode("utf-8"), "sha256": pin}


def build_manifest(coglet_id):
    return {
        "version": "1.0",
        "id": coglet_id,
        "subscriptions": [
            "speech.start",
            "speech.partial",
            "speech.end",
            "speech.barge_in",
            "action.outcome",
            "speech.position",
            "speech.work_intent",
            "speech.work_done",
            "intent.report",
            "screen.frame_ready",
            "screen.revoked",
            "overlay.action",
            "overlay.dismissed",
        ],
        "required_capabilities": [
            "speech.speak_chunk",
            "speech.session_open",
            "speech.session_close",
            "speech.work_result",
            "speech.work_state",
            "intent.request",
            "intent.cancel",
            "screen.active_window",
            "screen.capture",
            "overlay.state",
            "overlay.point",
            "overlay.highlight",
            "overlay.card",
            "overlay.pause",
            "overlay.resume",
            "overlay.clear",
        ],
        "exclusive_outputs": ["audio.mic", "audio.speaker", "overlay.surface"],
        "budgets": {
            "compute": 100_000_000,
            "compute_mode": speech_echo.COMPUTE_MODE,
            "memory_pages": 256,
            "wall_time_us": 5_000_000,
            "max_events": 16,
            "host_bytes": 1_000_000,
        },
    }


def default_coglet_hub_binary():
    candidates = [
        ROOT / "apps/softmax-mac/build/Build/Products/Debug/Softmax.app/Contents/Helpers/coglet-hub",
        ROOT / "target/release/coglet-hub",
        ROOT / "target/debug/coglet-hub",
    ]
    for path in candidates:
        if path.is_file() and os.access(path, os.X_OK):
            return path
    return None


def _run_hub(coglet_hub_bin, args):
    out = subprocess.check_output([str(coglet_hub_bin)] + args, text=True)
    return json.loads(out)


def install(
    *,
    output_dir: Path,
    wal: Path,
    hosted_hub: str,
    hosted_addresses: list[str],
    hosted_executor: str,
    coglet_hub_bin: Path,
    realtime_route: str = "gemini_live",
    hosted_actor: str | None = None,
    attending_hub: str | None = None,
    household: str | None = None,
    speech_surface: str | None = None,
    router_surface: str | None = None,
    timeout_us: int = 15_000_000,
    lifetime_s: int = 86_400,
    grant_ttl_us: int = 86_400_000_000,
    receiver_clock_offset: int | None = None,
):
    # A fresh Face runtime and an already-running hosted runtime do not share
    # a logical epoch. Missing deployment evidence must not silently mean zero.
    if type(receiver_clock_offset) is not int or not -(1 << 63) <= receiver_clock_offset < (1 << 63):
        raise ValueError("--receiver-clock-offset requires an explicit signed i64 runtime mapping")
    if realtime_route not in ("gemini_live", "openai_realtime"):
        raise ValueError("unsupported realtime route")
    if not _hex_re(hosted_hub, 64):
        raise ValueError("--hosted-hub must be 64 lowercase hex characters")
    if not _prefixed_hex(hosted_executor, "coglet:"):
        raise ValueError("--hosted-executor must be coglet:<64 hex>")
    if not hosted_addresses:
        raise ValueError("at least one --hosted-address ip:port is required")
    if hosted_actor is None:
        hosted_actor = hosted_hub
    if not _hex_re(hosted_actor, 64):
        raise ValueError("--hosted-actor must be 64 lowercase hex characters")
    if attending_hub is None:
        attending_hub = hosted_hub
    if not _hex_re(attending_hub, 64):
        raise ValueError("--attending-hub must be 64 lowercase hex characters")
    if household is None:
        household = uuid.uuid4().hex
    if not _hex_re(household, 32):
        raise ValueError("--household must be 32 lowercase hex characters")
    if speech_surface is None:
        speech_surface = "surface:" + hashlib.sha256(b"softmax-mac-speech:" + household.encode()).hexdigest()
    if router_surface is None:
        router_surface = "surface:" + hashlib.sha256(b"softmax-mac-router:" + household.encode()).hexdigest()
    if not _prefixed_hex(speech_surface, "surface:") or not _prefixed_hex(router_surface, "surface:") or speech_surface == router_surface:
        raise ValueError("distinct surface:<64 hex> speech and router identities are required")
    if not 0 < timeout_us <= 30_000_000:
        raise ValueError("--timeout-us must be in 1..30000000")
    if not coglet_hub_bin.is_file() or not os.access(coglet_hub_bin, os.X_OK):
        raise ValueError(f"coglet-hub binary is not executable: {coglet_hub_bin}")

    output_dir = Path(os.path.abspath(output_dir))
    wal = Path(wal)
    if not wal.is_absolute():
        raise ValueError("--wal must be an absolute path")
    wal = wal.parent.resolve() / wal.name
    if (
        wal.exists()
        or wal.is_symlink()
        or (output_dir / "runtime.json").exists()
        or (output_dir / "runtime.json").is_symlink()
    ):
        raise ValueError("refusing to replace existing runtime configuration or WAL")

    _prepare_runtime_directory(output_dir)
    hub_state = output_dir / "hub_state"
    _ensure_private_directory(hub_state)

    local_hub = _run_hub(coglet_hub_bin, ["identity", str(hub_state)])["hub"]
    face_key = hub_state / "face.key"
    face_coglet = _run_hub(coglet_hub_bin, ["coglet-identity", str(face_key)])["coglet"]
    if face_coglet == hosted_executor:
        raise ValueError("Face coglet identity collided with hosted executor")

    local_router = f"hub:{local_hub}"
    remote_router = f"hub:{hosted_hub}"
    attending = f"hub:{attending_hub}"
    pin_path = hub_state / "pin_work.json"
    pin_cfg = {
        "role": "Origin",
        "household": household,
        "local_router": local_router,
        "remote_router": remote_router,
        "attending": attending,
        "origin": face_coglet,
        "owner": face_coglet,
        "executor": hosted_executor,
        "send_actor": local_hub,
        "recv_actor": hosted_actor,
        "coglet_key_path": str(face_key),
    }
    pin_path.write_text(json.dumps(pin_cfg, indent=2) + "\n", encoding="utf-8")
    pin_path.chmod(0o600)
    try:
        _run_hub(coglet_hub_bin, ["pin-work", str(hub_state), str(pin_path)])
    finally:
        if pin_path.exists():
            pin_path.unlink()

    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target/face-app")).resolve()
    manifest_path = ROOT / "coglets/face/Cargo.toml"
    command = [
        "cargo",
        "rustc",
        "--manifest-path",
        str(manifest_path),
        "--target",
        "wasm32-wasip1",
        "--release",
        "--lib",
        "--locked",
        "--",
        "-C",
        "link-arg=--max-memory=16777216",
    ]
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    speech_echo.run(command, env=env)
    raw = (target / "wasm32-wasip1/release/coglet_face.wasm").read_bytes()
    guest = output_dir / "step.wasm"
    guest.write_bytes(raw)
    qualify_bin = os.environ.get("COGLET_QUALIFY_APPLE_GUEST")
    if qualify_bin:
        speech_echo.run([qualify_bin, str(guest)])
    else:
        speech_echo.run(
            [
                "cargo",
                "run",
                "--quiet",
                "--locked",
                "-p",
                "coglet-runtime",
                "--features",
                "native-engine",
                "--example",
                "qualify_apple_guest",
                "--",
                str(guest),
            ],
            env=env,
        )
    wasm = guest.read_bytes()
    if not wasm.startswith(b"\0asm\x01\0\0\0"):
        raise ValueError("compiler output is not core Wasm")

    source_commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    recipe = json.dumps(command, separators=(",", ":")).encode()
    provenance = {
        "version": "0.1",
        "source_commit": source_commit,
        "original_sha256": speech_echo.digest(raw),
        "rewritten_sha256": speech_echo.digest(wasm),
        "recipe_sha256": speech_echo.digest(recipe),
        "policy_sha256": speech_echo.digest((ROOT / "docs/adr/0003-determinism-rules.md").read_bytes()),
        "transform_sha256": speech_echo.digest((ROOT / "spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs").read_bytes()),
    }

    intent_catalog = _read_catalog(
        ROOT / "spec/catalogs/intent.catalog.v1.json",
        ROOT / "spec/catalogs/intent.catalog.v1.sha256",
    )
    screen_catalog = _read_catalog(
        ROOT / "apps/softmax-mac/Resources/Catalogs/screen.catalog.v1.json",
        ROOT / "apps/softmax-mac/Resources/Catalogs/screen.catalog.v1.sha256",
    )
    overlay_catalog = _read_catalog(
        ROOT / "apps/softmax-mac/Resources/Catalogs/overlay.catalog.v1.json",
        ROOT / "apps/softmax-mac/Resources/Catalogs/overlay.catalog.v1.sha256",
    )

    work_cfg = {
        "catalog_sha256": intent_catalog["sha256"],
        "speech_source": speech_surface,
        "router_source": router_surface,
        "executor": hosted_executor,
        "timeout_us": timeout_us,
    }
    work_bytes = json.dumps(work_cfg, separators=(",", ":")).encode("utf-8")

    setup = {
        "contract_profile": "surface-0.2",
        "manifest": build_manifest(face_coglet),
        "initial_files": {
            "/code/bin/step.wasm": wasm.hex(),
            "/code/build/provenance.cbor": encode(provenance).hex(),
            "/code/face/identity.json": json.dumps({"coglet": face_coglet}).encode().hex(),
            "/code/face/realtime.json": json.dumps({"route": realtime_route}).encode().hex(),
            "/code/face/work.json": work_bytes.hex(),
        },
        "initial_effect_ids": {"actions": [], "timers": [], "llm_requests": []},
        "initial_actions": [],
        "initial_timers": [],
        "initial_llm_requests": [],
        "initial_inbox_wakes": [],
    }

    runtime = {
        "wal": str(wal),
        "setup": setup,
        "trusted_extension_catalogs": [intent_catalog, screen_catalog, overlay_catalog],
        "native_schedule": {
            "trace_id": uuid.uuid4().hex,
            "seed": int.from_bytes(os.urandom(8), "big"),
            "runtime_bytes": 33_554_432,
            "stack_bytes": 262_144,
        },
    }
    binding = {"surface": speech_surface, "permitted_coglets": [face_coglet]}
    router_binding = {"surface": router_surface, "permitted_coglets": [face_coglet]}
    work_router = {
        "hub_state_dir": str(hub_state),
        "peering": {
            "links": [
                {
                    "household": household,
                    "local_router": local_router,
                    "remote_router": remote_router,
                    "attending": attending,
                }
            ],
            "drive": {
                "epoch": uuid.uuid4().hex,
                "initial_logical_us": 1000,
                "peers": {
                    remote_router: {
                        "receiver_clock_offset": receiver_clock_offset,
                        "addresses": hosted_addresses,
                    }
                },
            },
        },
        "lifetime_s": lifetime_s,
        "grant_ttl_us": grant_ttl_us,
        "runtime_epoch_at_start_us": 1000,
    }

    for name, value in [
        ("binding.json", binding),
        ("router_binding.json", router_binding),
        ("work_router.json", work_router),
        ("runtime.json", runtime),
        ("build.json", provenance),
    ]:
        path = output_dir / name
        path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
        path.chmod(0o600)

    surface = output_dir / "surface"
    surface.mkdir(mode=0o700, exist_ok=True)
    ledger = surface / "ledger.cbor"
    with ledger.open("xb") as f:
        f.write(encode({}))
        f.flush()
        os.fsync(f.fileno())
    ledger.chmod(0o600)

    summary = {
        "output_dir": str(output_dir),
        "wal": str(wal),
        "realtime_route": realtime_route,
        "face_coglet": face_coglet,
        "owner": face_coglet,
        "local_hub": local_hub,
        "hosted_hub": hosted_hub,
        "attending_hub": attending_hub,
        "hosted_executor": hosted_executor,
        "household": household,
        "speech_source": speech_surface,
        "router_source": router_surface,
        "send_actor": local_hub,
        "recv_actor": hosted_actor,
        "receiver_clock_offset": receiver_clock_offset,
    }
    print(json.dumps(summary, indent=2))
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    parser.add_argument("--wal", required=True, type=Path)
    parser.add_argument("--hosted-hub", required=True, help="Hosted coglet-hub EndpointId (64 lowercase hex)")
    parser.add_argument("--hosted-address", action="append", dest="hosted_addresses", required=True, help="Hosted coglet-hub QUIC ip:port")
    parser.add_argument("--hosted-executor", required=True, help="Hosted executor coglet:<64 hex>")
    parser.add_argument("--hosted-actor", help="Hosted actor 64 hex (defaults to --hosted-hub)")
    parser.add_argument("--attending-hub", help="Attending hub 64 hex (defaults to --hosted-hub)")
    parser.add_argument("--household", help="Shared 32-hex household ID")
    parser.add_argument("--speech-surface", help="Explicit speech surface:<64 hex>")
    parser.add_argument("--router-surface", help="Explicit work-router surface:<64 hex>")
    parser.add_argument("--realtime-route", choices=["gemini_live", "openai_realtime"], default="gemini_live")
    parser.add_argument("--coglet-hub", type=Path, help="Path to coglet-hub executable")
    parser.add_argument("--timeout-us", type=int, default=15_000_000)
    parser.add_argument("--receiver-clock-offset", type=int, required=True,
                        help="Hosted receiver logical time minus Face logical time (microseconds), from a trusted paired runtime sample for this lifetime; zero must be explicit")
    args = parser.parse_args()

    coglet_hub_bin = args.coglet_hub or default_coglet_hub_binary()
    if coglet_hub_bin is None:
        parser.error("--coglet-hub is required when no built helper is present")

    install(
        output_dir=args.output_dir,
        wal=args.wal,
        hosted_hub=args.hosted_hub,
        hosted_addresses=args.hosted_addresses,
        hosted_executor=args.hosted_executor,
        coglet_hub_bin=coglet_hub_bin,
        realtime_route=args.realtime_route,
        hosted_actor=args.hosted_actor,
        attending_hub=args.attending_hub,
        household=args.household,
        speech_surface=args.speech_surface,
        router_surface=args.router_surface,
        timeout_us=args.timeout_us,
        receiver_clock_offset=args.receiver_clock_offset,
    )


if __name__ == "__main__":
    main()
