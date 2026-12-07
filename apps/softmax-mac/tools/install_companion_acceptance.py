#!/usr/bin/env python3
"""Build or explicitly install the attended ADR-0049 guest; never replace a WAL."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import uuid

ROOT = Path(__file__).resolve().parents[3]
PROFILE = "adr0049-attended-v1"
OPERATIONS = (
    "speech.speak_chunk speech.session_open speech.session_close screen.capture screen.document "
    "overlay.point overlay.highlight overlay.card overlay.sketch overlay.figure overlay.edit "
    "overlay.pause overlay.resume overlay.clear browser.open browser.snapshot browser.extract browser.batch "
    "browser.screenshot browser.keep browser.close browser.commit mcp.call mcp.write_call macos.script macos.step"
).split()
FAMILIES = ("screen", "overlay", "browser", "mcp", "macos")

def digest(raw):
    return hashlib.sha256(raw).hexdigest()

def closed(pairs):
    value = {}
    for k, v in pairs:
        if k in value:
            raise ValueError("duplicate JSON field")
        value[k] = v
    return value

def load(path):
    return json.loads(Path(path).read_text(), object_pairs_hook=closed)

def principal(s, prefix):
    return isinstance(s, str) and re.fullmatch(re.escape(prefix) + "[0-9a-f]{64}", s) is not None

def validate(config, grants):
    if (not isinstance(config, dict) or set(config) != {"profile", "coglet", "surface", "operations", "commands"}
            or config["profile"] != PROFILE or not principal(config["coglet"], "coglet:")
            or not principal(config["surface"], "surface:")):
        raise ValueError("invalid attended acceptance configuration")
    ops, commands = config["operations"], config["commands"]
    if (not isinstance(ops, list) or not all(isinstance(o, str) for o in ops)
            or len(set(ops)) != len(ops) or not set(ops) <= set(OPERATIONS)
            or len(grants) != len(set(grants)) or set(grants) != set(ops)):
        raise ValueError("repeat --grant for every exact selected operation; no implicit grants")
    if not isinstance(commands, dict) or not 1 <= len(commands) <= 32:
        raise ValueError("select 1...32 reviewed literal commands")
    for phrase, command in commands.items():
        if (not isinstance(phrase, str) or not phrase.startswith("acceptance ") or not phrase.isascii()
                or phrase.strip() != phrase or len(phrase) > 96
                or not isinstance(command, dict) or set(command) != {"capability", "args"}
                or command["capability"] not in ops or not isinstance(command["args"], dict)):
            raise ValueError("invalid literal command")
    def control(v):
        if isinstance(v, float):
            raise ValueError("control arguments must be float-free")
        if isinstance(v, int) and not -(2**63) <= v < 2**64:
            raise ValueError("control integer outside wire bounds")
        if isinstance(v, dict):
            for k, x in v.items():
                if not isinstance(k, str):
                    raise ValueError("control map keys must be text")
                control(x)
        if isinstance(v, list):
            for x in v:
                control(x)
    control(commands)
    raw = json.dumps(config, separators=(",", ":")).encode()
    if len(raw) > 65536:
        raise ValueError("acceptance configuration exceeds 65536 bytes")
    return raw

def build_bundle(destination):
    """Release hook: real SDK Wasm and the existing R3 publication validator."""
    destination = Path(destination)
    destination.mkdir(parents=True, exist_ok=False)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target/companion-acceptance")).resolve()
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    command = ["cargo", "rustc", "--manifest-path", str(ROOT / "coglets/companion-acceptance/Cargo.toml"),
               "--locked", "--release", "--target", "wasm32-wasip1", "--lib", "--", "-C", "link-arg=--max-memory=16777216"]
    subprocess.run(command, cwd=ROOT, env=env, check=True)
    raw = (target / "wasm32-wasip1/release/coglet_companion_acceptance.wasm").read_bytes()
    guest = destination / "step.wasm"
    guest.write_bytes(raw)
    qualify = os.environ.get("COGLET_QUALIFY_APPLE_GUEST")
    qualification = ([qualify, str(guest)] if qualify else ["cargo", "run", "--locked", "--quiet", "-p", "coglet-runtime",
                     "--features", "native-engine", "--example", "qualify_apple_guest", "--", str(guest)])
    subprocess.run(qualification, cwd=ROOT, env=env, check=True)
    catalogs = []
    for family in FAMILIES:
        p = ROOT / f"apps/softmax-mac/Resources/Catalogs/{family}.catalog.v1.json"
        content, pin = p.read_bytes(), p.with_suffix(".sha256").read_text().strip()
        if digest(content) != pin:
            raise ValueError("catalog pin mismatch")
        catalogs.append({"json": content.decode(), "sha256": pin})
    metadata = {"profile": PROFILE, "source_commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
                "original_sha256": digest(raw), "wasm_sha256": digest(guest.read_bytes()), "catalogs": catalogs}
    # Match the normal guest publication provenance, without requiring a source
    # checkout or a CBOR dependency on the installed Mac.
    import sys
    sys.path.insert(0, str(ROOT / "conformance"))
    from wire import encode
    provenance = {"version": "0.1", "source_commit": metadata["source_commit"],
                  "original_sha256": metadata["original_sha256"], "rewritten_sha256": metadata["wasm_sha256"],
                  "recipe_sha256": digest(json.dumps(command, separators=(",", ":")).encode()),
                  "policy_sha256": digest((ROOT / "docs/adr/0003-determinism-rules.md").read_bytes()),
                  "transform_sha256": digest((ROOT / "spikes/cross-engine-hash/host-wasmtime/src/nancanon.rs").read_bytes())}
    metadata["provenance_cbor"] = encode(provenance).hex()
    (destination / "bundle.json").write_text(json.dumps(metadata, indent=2) + "\n")
    shutil.copyfile(Path(__file__), destination / "install_companion_acceptance.py")
    shutil.copyfile(ROOT / "conformance/wire.py", destination / "acceptance_wire.py")
    for name in ("README.md", "example.json"):
        shutil.copyfile(ROOT / "coglets/companion-acceptance" / name, destination / name)

def install(bundle, output, wal, config, grants, *, router_surface=None, mcp_surface=None):
    raw = validate(config, grants)
    wants_mcp = any(op.startswith("mcp.") for op in grants)
    if wants_mcp:
        if (not principal(router_surface, "surface:") or not principal(mcp_surface, "surface:")
                or len({config["surface"], router_surface, mcp_surface}) != 3):
            raise ValueError("MCP selection requires explicit distinct --router-surface and --mcp-surface identities")
    elif router_surface is not None or mcp_surface is not None:
        raise ValueError("MCP identities require explicit MCP operation selection")
    bundle, output, wal = Path(bundle), Path(output).absolute(), Path(wal)
    if not wal.is_absolute() or wal.parent != output or wal.exists():
        raise ValueError("WAL must be a new absolute path inside the selected runtime directory")
    metadata = load(bundle / "bundle.json")
    wasm = (bundle / "step.wasm").read_bytes()
    if metadata["profile"] != PROFILE or digest(wasm) != metadata["wasm_sha256"] or not wasm.startswith(b"\0asm\x01\0\0\0"):
        raise ValueError("acceptance bundle mismatch")
    catalogs = metadata["catalogs"]
    if len(catalogs) != 5 or {json.loads(c["json"])["namespace"] for c in catalogs} != set(FAMILIES):
        raise ValueError("acceptance requires five distinct pinned catalog families")
    for c in catalogs:
        if digest(c["json"].encode()) != c["sha256"]:
            raise ValueError("catalog digest mismatch")
    mcp_ledger = None
    if wants_mcp:
        spec = importlib.util.spec_from_file_location("acceptance_wire", bundle / "acceptance_wire.py")
        if spec is None or spec.loader is None:
            raise ValueError("missing bundled frozen CBOR codec")
        codec = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(codec)
        mcp_pin = next(c["sha256"] for c in catalogs if json.loads(c["json"])["namespace"] == "mcp")
        # Same identity/catalog-fenced initial SDK state as the supported
        # provision_mcp_identity installer; no helper grants or attachment.
        mcp_ledger = codec.encode({"identity": mcp_surface, "contract_profile": "surface-0.2", "catalog_pin": mcp_pin,
                                  "epoch": 0, "work_epoch": 0, "sequence": 0, "killed": False,
                                  "running": False, "records": {}})
    # Exclusive fresh-directory creation rejects symlinks, partial prior installs,
    # and live installations. No runtime.json/WAL repair or history deletion.
    resources = ["audio.mic", "audio.speaker"]
    if any(op.startswith("overlay.") for op in grants):
        resources.append("overlay.surface")
    if "macos.step" in grants:
        resources.append("macos.gui")
    runtime = {"wal": str(wal), "setup": {"contract_profile": "surface-0.2",
        "manifest": {"version": "1.0", "id": config["coglet"], "subscriptions": ["speech.start", "speech.end", "action.outcome"],
                     "required_capabilities": sorted(grants), "exclusive_outputs": resources,
                     "budgets": {"compute": 100000000, "compute_mode": "wamr-2.4.3-fast-cumulative-v1", "memory_pages": 256,
                                 "wall_time_us": 5000000, "max_events": 16, "host_bytes": 1000000}},
        "initial_files": {"/code/bin/step.wasm": wasm.hex(), "/code/acceptance/config.json": raw.hex(),
                          "/code/build/provenance.cbor": metadata["provenance_cbor"]},
        "initial_effect_ids": {"actions": [], "timers": [], "llm_requests": []},
        "initial_actions": [], "initial_timers": [], "initial_llm_requests": [], "initial_inbox_wakes": []},
        "trusted_extension_catalogs": catalogs,
        "native_schedule": {"trace_id": uuid.uuid4().hex, "seed": int.from_bytes(os.urandom(8), "big"), "runtime_bytes": 33554432, "stack_bytes": 262144}}
    if len(json.dumps(runtime, indent=2).encode()) + 1 > 4_194_304:
        raise ValueError("published configuration exceeds native 4 MiB admission bound")
    output.mkdir(mode=0o700, parents=False, exist_ok=False)
    binding = {"surface": config["surface"], "permitted_coglets": [config["coglet"]]}
    documents = [("runtime.json", runtime), ("binding.json", binding), ("build.json", metadata)]
    if wants_mcp:
        documents += [("router_binding.json", {"surface": router_surface, "permitted_coglets": [config["coglet"]]}),
                      ("mcp-binding.json", {"surface": mcp_surface, "permitted_coglets": [config["coglet"]]})]
    for name, value in documents:
        with (output / name).open("x") as f:
            os.fchmod(f.fileno(), 0o600)
            json.dump(value, f, indent=2)
            f.write("\n")
    surface = output / "surface"
    surface.mkdir(mode=0o700)
    with (surface / "ledger.cbor").open("xb") as f:
        os.fchmod(f.fileno(), 0o600)
        f.write(b"\xa0")  # deterministic empty-map ledger, not a WAL edit
    if mcp_ledger is not None:
        with (output / ".mcp-install-reserved").open("xb") as f:
            os.fchmod(f.fileno(), 0o600)
            f.write(b"MCP identity installation reserved; do not remove to reset history\n")
        mcp_directory = output / "mcp-surface"
        mcp_directory.mkdir(mode=0o700)
        with (mcp_directory / "ledger.cbor").open("xb") as f:
            os.fchmod(f.fileno(), 0o600)
            f.write(mcp_ledger)
    return runtime

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--build-bundle", type=Path)
    p.add_argument("--bundle", type=Path, default=Path(__file__).parent)
    p.add_argument("--guest", choices=["adr0049-attended-v1"])
    p.add_argument("--config", type=Path)
    p.add_argument("--output-dir", type=Path)
    p.add_argument("--wal", type=Path)
    p.add_argument("--grant", action="append", default=[])
    p.add_argument("--router-surface", help="Explicit distinct installed router identity for MCP attachment")
    p.add_argument("--mcp-surface", help="Explicit distinct MCP helper surface identity")
    a = p.parse_args()
    if a.build_bundle:
        if a.guest or a.config or a.output_dir or a.wal or a.grant or a.router_surface or a.mcp_surface:
            p.error("build and install are separate operations")
        build_bundle(a.build_bundle)
    else:
        if not all((a.guest, a.config, a.output_dir, a.wal)):
            p.error("explicit --guest, --config, --output-dir and --wal required")
        install(a.bundle, a.output_dir, a.wal, load(a.config), a.grant,
                router_surface=a.router_surface, mcp_surface=a.mcp_surface)
        print("Installed attended acceptance configuration; native grants/consent remain revocable.")

if __name__ == "__main__":
    main()
