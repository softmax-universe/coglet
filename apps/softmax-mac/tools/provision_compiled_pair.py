#!/usr/bin/env python3
"""Retained-key compiled pair provisioning, not embedding-JSON installation.

prepare runs with the router stopped; deploy runs after the operator starts the
router with the emitted protected config and the already-enrolled device. No
keys, peer enrollment, runtime authority or native consent are synthesized.
"""
import argparse
import shutil
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import uuid
import time

from install_speech_echo import (browser_catalogs, closed_pairs, prepare_browser_work,
                                 prepare_face_work, WORK_GRANTS, BROWSER_GRANTS)


def private_json(path, limit=32 * 1024 * 1024):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        meta = os.fstat(stream.fileno())
        if (not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid()
                or meta.st_mode & 0o077 or meta.st_nlink != 1 or meta.st_size > limit):
            raise ValueError("expected bounded operator-owned private JSON")
        raw = stream.read(limit + 1)
    if len(raw) > limit:
        raise ValueError("configuration too large")
    return json.loads(raw, object_pairs_hook=closed_pairs)


def create(path, raw):
    path = Path(path)
    with path.open("xb") as stream:
        os.chmod(path, 0o600)
        stream.write(raw)
        stream.flush()
        os.fsync(stream.fileno())


def save(path, value):
    create(path, json.dumps(value, sort_keys=True, separators=(",", ":")).encode())


def invoke(command):
    # stderr is deliberately not included in retained public receipts.
    result = subprocess.run(list(map(str, command)), check=False, capture_output=True)
    try:
        value = json.loads(result.stdout, object_pairs_hook=closed_pairs)
    except (ValueError, UnicodeError):
        raise RuntimeError("provisioning command refused: " + str(command[1])) from None
    return result.returncode, value


def absolute(value):
    path = Path(value)
    if not path.is_absolute():
        raise ValueError("all operator paths must be absolute")
    return path


def artifact(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        meta = os.fstat(stream.fileno())
        if (not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid()
                or meta.st_nlink != 1 or meta.st_mode & 0o022 or meta.st_size > 8 * 1024 * 1024):
            raise ValueError("expected bounded owned compiler artifact")
        raw = stream.read(8 * 1024 * 1024 + 1)
    if len(raw) > 8 * 1024 * 1024 or not raw.startswith(b"\0asm\x01\0\0\0"):
        raise ValueError("expected original compiler core Wasm artifact")
    return raw


def materialize(runtime, destination, coglet):
    """Import only /code bytes and manifest, never WAL, trace, setup or grants."""
    setup = private_json(runtime)["setup"]
    if setup["manifest"]["id"] != coglet:
        raise ValueError("prepared manifest differs from retained-key registration")
    files = setup["initial_files"]
    if not isinstance(files, dict) or not 1 <= len(files) <= 256:
        raise ValueError("invalid prepared code tree")
    destination.mkdir(mode=0o700)
    for name, value in files.items():
        if (not name.startswith("/code/") or not isinstance(value, str)
                or len(value) > 16 * 1024 * 1024 or not re.fullmatch(r"(?:[0-9a-f]{2})*", value)):
            raise ValueError("only exact /code hexadecimal bytes can be imported")
        relative = name.removeprefix("/code/")
        if any(not re.fullmatch(r"[A-Za-z0-9_.-]{1,128}", p)
               or p in (".", "..") or p.lower() == ".git" for p in relative.split("/")):
            raise ValueError("invalid code path")
        if relative in ("manifest.json", "build/provenance.cbor"):
            # The publication builder regenerates provenance 2.0 from retained
            # source/recipe/policy/tool/original/output, not the old installer.
            continue
        path = destination / relative
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        create(path, bytes.fromhex(value))
    save(destination / "manifest.json", setup["manifest"])
    return setup["manifest"]


def receipt_rotation(expected, replacement):
    """Structural config merge only; production CLI/Authority verify signatures."""
    old, new = expected["statement"], replacement["statement"]
    policy = {**new, "generation": old["generation"], "expires": old["expires"],
              "methods": old["methods"]}
    return (policy == old and "hub.receipt" not in old["methods"]
            and set(new["methods"]) == set(old["methods"]) | {"hub.receipt"}
            and len(new["methods"]) == len(old["methods"]) + 1
            and new["generation"] > old["generation"]
            and new["expires"] <= old["expires"]
            and replacement["signer"] == expected["signer"])


def merge_exact(entries, added, key, *, expected=None):
    result = list(entries)
    old = [item for item in result if item[key] == added[key]]
    if old and (len(old) != 1 or old[0] != added):
        if (expected is None or len(old) != 1 or key != "coglet" or expected != old[0]
                or {**added, "delegation": expected["delegation"]} != expected
                or not receipt_rotation(expected["delegation"], added["delegation"])):
            raise ValueError("conflicting protected router record: " + key)
        return [added if item == expected else item for item in result]
    if not old:
        result.append(added)
    return result


def selected_operations(registration, required):
    selected = {e["kind"] for e in registration["events"]}
    selected.update(a["capability"] for a in registration["actions"])
    if not required <= selected:
        raise ValueError("registration lacks explicitly selected pair operations")
    return sorted(required & selected)


def target_pin(runtime_path, registration):
    runtime = private_json(runtime_path)
    if (runtime["setup"].get("contract_profile") != "surface-0.2"
            or runtime.get("trusted_extension_catalogs") != browser_catalogs()):
        raise ValueError("pair requires the exact intent v2/browser v1 catalog set")
    return {"contract_profile": "surface-0.2", "trusted_extension_catalogs": browser_catalogs(),
            "grant_generation": registration["grant_generation"],
            "delegation_generation": registration["delegation"]["statement"]["generation"],
            "native_schedule": runtime["native_schedule"]}


DEPLOY_METHODS = frozenset({"manage.patch", "hub.receipt", "hub.status", "hub.install", "hub.start"})


def preflight_registration(receipt, router, now):
    """Intersect real signed preview, exact proposed peer grants and operator ceilings.

    This is planned configuration admission, not proof grants are installed on
    either host. Production dispatch independently rechecks live Authority.
    """
    registration = receipt["registration"]
    statement = registration["delegation"]["statement"]
    peer = receipt["peer"]
    operator = router.get("operator", {})
    if (statement["device"] != registration["device"]
            or statement["coglet"] != registration["coglet"]
            or peer["device"] != registration["device"]
            or not DEPLOY_METHODS <= set(statement["methods"])
            or statement["expires"] <= now
            or operator.get("actor") != "hub:" + statement["hub"]
            or "deploy" not in operator.get("operations", [])):
        raise ValueError("pair lacks signed deploy/receipt authority")
    for method in DEPLOY_METHODS:
        grants = [g for g in peer["grants"] if g["method"] == method
                  and g.get("target") == registration["coglet"]]
        ceilings = [g for g in operator.get("grants", []) if g["method"] == method
                    and g.get("target") == registration["coglet"]
                    and g["peer"] == registration["device"]]
        if (len(grants) != 1 or len(ceilings) != 1
                or grants[0]["generation"] != registration["grant_generation"]
                or not now < grants[0]["expires"] <= statement["expires"]
                or not grants[0]["expires"] <= ceilings[0]["max_expires_unix_s"]):
            raise ValueError("pair lacks exact-target deploy grant intersection: " + method)


def prepare(plan_path):
    plan = private_json(plan_path, 1024 * 1024)
    if set(plan) - {"receiver_config"} != {"hub_root", "hub_binary", "coglet_binary", "router_config",
                     "operator_socket", "qualification", "output", "face", "browser"}:
        raise ValueError("invalid closed pair provisioning plan")
    root, hub = absolute(plan["hub_root"]), absolute(plan["hub_binary"])
    output = absolute(plan["output"])
    if output.exists():
        raise ValueError("refusing to replace pair preparation; deploy the retained output")
    router = private_json(absolute(plan["router_config"]), 1024 * 1024)
    absolute(plan["coglet_binary"])
    absolute(plan["operator_socket"])
    # Never fall back to coglet-hub identity: it can generate a replacement key.
    receipts = {}
    for role in ("face", "browser"):
        entry = plan[role]
        if set(entry) != {"registration", "runtime", "original_wasm", "source_root", "profile_id",
                          "delegation_id", "generation"}:
            raise ValueError("invalid closed pair member")
        registration = absolute(entry["registration"])
        code, receipt = invoke([hub, "preview-coglet-registration", root, registration])
        if code != 0:
            raise ValueError("registration did not complete")
        preflight_registration(receipt, router, time.time())
        receipts[role] = receipt
    # BOTH members must pass before either immutable registration is admitted.
    for role in ("face", "browser"):
        code, receipt = invoke([hub, "register-coglet", root, absolute(plan[role]["registration"])])
        if code != 0 or receipt != receipts[role]:
            raise ValueError("registration differs from authenticated preview")
    output.mkdir(mode=0o700)
    try:
        return prepare_registered(plan, router, receipts, output)
    except BaseException:
        # Only our successfully reserved new directory is removed. Registration
        # itself is retained and deterministic, so a failed preparation retries
        # without generating principals or overwriting completed deployment IDs.
        shutil.rmtree(output)
        raise


def prepare_registered(plan, router, receipts, output):
    hub = absolute(plan["hub_binary"])
    members = {}
    target_pins = {}
    for role in ("face", "browser"):
        entry, receipt = plan[role], receipts[role]
        registration = receipt["registration"]
        directory = output / (role + "-input")
        manifest = materialize(absolute(entry["runtime"]), directory, registration["coglet"])
        # The embedding installer rewrites its copy. Publication custody must
        # retain the ORIGINAL Cargo output, not relabel that copy as original.
        original = artifact(absolute(entry["original_wasm"]))
        (directory / "bin/step.wasm").unlink()
        create(directory / "bin/step.wasm", original)
        target_pins[registration["coglet"]] = target_pin(absolute(entry["runtime"]), registration)
        members[role] = {"code_root": str(directory),
                         "source_root": str(absolute(entry["source_root"])),
                         "device": registration["device"], "coglet": registration["coglet"],
                         "profile_id": entry["profile_id"], "generation": entry["generation"],
                         "delegation": {"id": entry["delegation_id"], "signed": registration["delegation"]}}
        if not manifest.get("subscriptions") or not manifest.get("required_capabilities"):
            raise ValueError("pair must have real capability-bearing manifests")
        save(output / (role + "-registration.json"), receipt)
        router["coglets"] = merge_exact(router.get("coglets", []), registration, "coglet")
        # Both registrations may target the SAME enrolled peer. Merge exact
        # method+target grants, retaining every pre-existing protected grant.
        peer = receipt["peer"]
        matches = [p for p in router.get("peers", []) if p["device"] == peer["device"]]
        if len(matches) > 1:
            raise ValueError("duplicate protected peer")
        if matches:
            for grant in peer["grants"]:
                matches[0]["grants"] = merge_grants(matches[0]["grants"], grant)
        else:
            router.setdefault("peers", []).append(peer)
    # Reuse the unsigned installer's CLOSED syntax validation. These checks are
    # not presented as authenticated BrowserRegistration or runtime authority.
    face_code, browser_code = Path(members["face"]["code_root"]), Path(members["browser"]["code_root"])
    browser_config = private_json(browser_code / "browser-work/config.json")
    prepare_browser_work(browser_code / "browser-work/config.json",
                         coglet=members["browser"]["coglet"],
                         surface=browser_config["binding"]["browser_adapter"],
                         grants=selected_operations(receipts["browser"]["registration"], BROWSER_GRANTS))
    face_config = private_json(face_code / "face/work.json")
    prepare_face_work(face_code / "face/work.json", coglet=members["face"]["coglet"],
                      surface=face_config["speech_source"],
                      grants=selected_operations(receipts["face"]["registration"], WORK_GRANTS))
    compiler_plan = {**members, "qualification": plan["qualification"], "output": str(output / "compiled")}
    save(output / "compiler-plan.json", compiler_plan)
    code, prepared = invoke([hub, "prepare-compiled-pair", output / "compiler-plan.json"])
    if code != 0:
        raise ValueError("compiled pair preparation did not complete")
    deployments = []
    for recipe in prepared["recipes"]:
        router["recipes"] = merge_exact_recipe(router.get("recipes", []), recipe)
        deployments.append({"operation_id": uuid.uuid4().hex,
            "device": recipe["target"]["device"], "target": recipe["target"]["coglet"],
            "source_tree": recipe["profile"]["source_sha256"],
            "build_profile": recipe["profile"]["id"], "delegation_id": recipe["delegation"]["id"]})
    save(output / "router.json", router)
    save(output / "target-pins.json", target_pins)
    if "receiver_config" in plan:
        receiver = retained_receiver(plan["receiver_config"], router, receipts, target_pins)
        save(output / "receiver.json", receiver)
    state = {"coglet_binary": plan["coglet_binary"], "operator_socket": plan["operator_socket"],
             "deployments": deployments, "signed": False, "installed": False,
             "runtime_authority_installed": False}
    save(output / "deployment.json", state)
    return {"output": str(output), "router_config": str(output / "router.json"),
            "deployment": str(output / "deployment.json"), "installed": False}


def retained_receiver(path, router, receipts, target_pins):
    """Bind public pins only; never create Authority, grants, consent or keys."""
    receiver = private_json(absolute(path), 1024 * 1024)
    registrations = [receipts[role]["registration"] for role in ("face", "browser")]
    devices = {r["device"] for r in registrations}
    hubs = {r["delegation"]["statement"]["hub"] for r in registrations}
    if (devices != {receiver.get("device")} or hubs != {receiver.get("hub")}
            or receiver.get("identity_stdin") is not True
            or receiver.get("identity_path") is not None
            or receiver.get("invite") is not None):
        raise ValueError("retained receiver requires exact enrolled pair pins and pipe identity")
    for field in ("authority_path", "validator_path", "wal_root", "quarantine"):
        absolute(receiver[field])
    # Preserve operator-selected adapters, capability grants, local interlocks
    # and readiness/work composition. Emitted pins confer none of those grants.
    targets = dict(receiver.get("targets", {}))
    for coglet, pin in target_pins.items():
        if coglet in targets and targets[coglet] != pin:
            raise ValueError("conflicting protected receiver target")
        targets[coglet] = pin
    receiver["targets"] = targets
    return receiver


def merge_grants(grants, added, *, expected=None):
    matching = [g for g in grants if (g["method"], g.get("target")) == (added["method"], added.get("target"))]
    if matching and (len(matching) != 1 or matching[0] != added):
        if (expected is None or len(matching) != 1 or expected != matching[0]
                or {**added, "generation": expected["generation"], "expires": expected["expires"]} != expected
                or added["generation"] <= expected["generation"]
                or added["expires"] > expected["expires"]):
            raise ValueError("conflicting protected peer grant")
        return [added if item == expected else item for item in grants]
    return grants if matching else [*grants, added]


def merge_exact_recipe(recipes, added, *, expected=None):
    matches = [r for r in recipes if r["target"]["coglet"] == added["target"]["coglet"]]
    if matches and (len(matches) != 1 or matches[0] != added):
        if (expected is None or len(matches) != 1 or expected != matches[0]
                or {**added, "delegation": expected["delegation"]} != expected
                or added["delegation"]["id"] != expected["delegation"]["id"]
                or not receipt_rotation(expected["delegation"]["signed"], added["delegation"]["signed"])):
            raise ValueError("conflicting protected build recipe")
        return [added if item == expected else item for item in recipes]
    return recipes if matches else [*recipes, added]


def deploy(state_path):
    state_path = absolute(state_path)
    state = private_json(state_path, 1024 * 1024)
    if len(state["deployments"]) != 2 or len({d["target"] for d in state["deployments"]}) != 2:
        raise ValueError("requires the distinct retained pair")
    attempts = state_path.parent / "attempts"
    attempts.mkdir(mode=0o700, exist_ok=True)
    receipts = []
    for deployment in state["deployments"]:
        command = [absolute(state["coglet_binary"]), "deploy", "--operator-socket",
                   absolute(state["operator_socket"])]
        for key, value in deployment.items():
            command.extend(["--" + key.replace("_", "-"), value])
        code, receipt = invoke(command)
        save(attempts / (deployment["operation_id"] + "-" + uuid.uuid4().hex + ".json"), receipt)
        if (code != 0 or receipt.get("receipt", {}).get("state") != "applied"
                or receipt.get("operation_id") != deployment["operation_id"]):
            # Never proceed to the second member across a queued/unknown/failure
            # boundary. Retry this command with the SAME deployment.json.
            return {"installed": False, "receipt": receipt, "retry_same_plan": str(state_path)}
        receipts.append(receipt)
    return {"signed": True, "installed": True, "receipts": receipts,
            "runtime_authority_installed": "requires existing authenticated device provisioning",
            "native_browser_qualification": "not performed"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("prepare", "deploy"))
    parser.add_argument("plan", type=Path)
    args = parser.parse_args()
    print(json.dumps((prepare if args.operation == "prepare" else deploy)(args.plan), sort_keys=True))


if __name__ == "__main__":
    main()
