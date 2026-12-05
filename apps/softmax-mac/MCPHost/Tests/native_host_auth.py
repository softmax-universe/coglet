#!/usr/bin/env python3
"""Real signed-process authentication proof for the macOS production helper.

uv run --with cbor2 python native_host_auth.py /path/to/SoftmaxMCPHost \
    --signing-identity <existing-Developer-ID-certificate-fingerprint>

Uses private scratch and explicitly selected existing signing authority only.
No test requirement override, trust-store edits, OAuth, MCP tool or UI actions.
The helper need not be signed: this tests its production audit-token peer check,
not the enclosing application's signature/install/universal-bundle qualification.
"""
import argparse
import io
import json
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import uuid


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def command(args):
    result = subprocess.run(args, capture_output=True, timeout=30)
    if result.returncode != 0:
        raise RuntimeError(f"{Path(args[0]).name} failed ({result.returncode}): "
                           + result.stderr.decode(errors="replace"))
    return result


def team_id(executable):
    output = command(["/usr/bin/codesign", "-d", "--verbose=4", str(executable)]).stderr.decode()
    match = re.search(r"^TeamIdentifier=([A-Z0-9]{10})$", output, re.MULTILINE)
    if match is None:
        raise AssertionError("fixture must carry an actual Apple Developer Team ID")
    return match.group(1)


def start_helper(helper, case, team, identifier, uid):
    case.mkdir(mode=0o700)
    config = {
        "identity": "surface:" + "a" * 64, "owner": "coglet:" + "b" * 64,
        "runtimeUID": uid, "teamID": team, "runtimeSigningIdentifier": identifier,
        "runDirectory": str(case / "run"), "ledgerDirectory": str(case / "ledger"),
        "newIdentity": True, "grants": {"operations": [], "expires": 600000000},
        "pins": [], "localServers": [], "managedServers": [],
    }
    config_path = case / "host.json"
    config_path.write_text(json.dumps(config))
    config_path.chmod(0o600)
    sock = case / "run" / "mcp.sock"
    token = case / "run" / "mcp.token"
    require(len(os.fsencode(sock)) < 104, "scratch path exceeds Darwin UDS bound")
    stderr = (case / "stderr").open("wb")
    proc = subprocess.Popen([str(helper), str(config_path)], stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=stderr, env={})
    stderr.close()
    try:
        deadline = time.monotonic() + 10
        private_paths = ((sock, 0o600), (token, 0o600), (sock.parent, 0o700))
        # bind creates a socket path before chmod/listen and token creation precedes
        # its write. Wait for complete private state, not mere pathname existence.
        def files_ready():
            try:
                return (all(stat.S_IMODE(path.stat().st_mode) == mode for path, mode in private_paths)
                        and token.stat().st_size == 32)
            except FileNotFoundError:
                return False
        while not files_ready():
            require(proc.poll() is None, "helper exited before socket became ready")
            require(time.monotonic() < deadline, "helper startup deadline")
            time.sleep(0.02)
        # The native connecting peer separately retries pre-listen ECONNREFUSED,
        # before sending any bearer bytes. A failure to connect is never refusal.
        return proc, sock, token
    except BaseException:
        proc.kill()
        proc.wait(timeout=5)
        raise


def stop_helper(proc, sock, token, graceful):
    try:
        if graceful:
            require(proc.poll() is None, "refused peer killed the listener")
            proc.send_signal(signal.SIGTERM)
            require(proc.wait(timeout=5) == 0, "helper SIGTERM did not exit cleanly")
        else:
            # A successfully admitted peer disconnect is terminal; no live
            # authority or listener may survive its ordinary transport EOF.
            require(proc.wait(timeout=5) == 0, "authenticated disconnect did not stop helper")
        require(not sock.exists() and not token.exists(), "helper left socket/token after exit")
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("helper", type=Path)
    parser.add_argument("--signing-identity", required=True,
                        help="explicit existing Apple Developer ID certificate SHA-1 fingerprint")
    args = parser.parse_args()
    require(sys.platform == "darwin", "native authentication requires macOS; no portable pass")
    require(re.fullmatch(r"[0-9A-Fa-f]{40}", args.signing_identity) is not None,
            "provide an exact existing certificate fingerprint")
    import cbor2
    binary = args.helper.resolve(strict=True)
    tests = Path(__file__).resolve().parent
    catalogs = tests.parents[1] / "Resources" / "Catalogs"
    with tempfile.TemporaryDirectory(prefix="ma-") as temporary:
        root = Path(temporary)
        root.chmod(0o700)
        identifier = "com.softmax.tests.mcp.peer." + uuid.uuid4().hex
        positive, foreign = root / "peer", root / "foreign"
        command(["/usr/bin/xcrun", "clang", "-std=c11", "-Wall", "-Wextra", "-Werror",
                 str(tests / "native_auth_peer.c"), "-o", str(positive)])
        shutil.copy2(positive, foreign)
        weak = root / "unhardened"
        shutil.copy2(positive, weak)
        command(["/usr/bin/codesign", "--force", "--sign", args.signing_identity,
                 "--identifier", identifier, "--timestamp=none", str(weak)])
        weak_details = command(["/usr/bin/codesign", "-d", "--verbose=4", str(weak)]).stderr.decode()
        flags = re.search(r"\bflags=0x([0-9a-fA-F]+)", weak_details)
        require(flags is not None and not (int(flags.group(1), 16) & 0x10000),
                "unhardened negative control unexpectedly has hardened runtime")
        for peer, name in ((positive, identifier), (foreign, identifier + ".foreign")):
            command(["/usr/bin/codesign", "--force", "--sign", args.signing_identity,
                     "--identifier", name, "--options", "runtime", "--timestamp=none", str(peer)])
            command(["/usr/bin/codesign", "--verify", "--strict", str(peer)])
        team = team_id(positive)
        require(team_id(foreign) == team, "foreign-identifier case must isolate identifier, not Team")
        requirement = f'anchor apple generic and certificate leaf[subject.OU] = "{team}" and identifier "{identifier}"'
        command(["/usr/bin/codesign", "--verify", "-R=" + requirement, str(positive)])
        command(["/usr/bin/codesign", "--verify", "-R=" + requirement, str(weak)])
        require(team_id(weak) == team, "unhardened case must isolate flags, not Team or identity")
        negative_check = subprocess.run(["/usr/bin/codesign", "--verify", "-R=" + requirement, str(foreign)],
                                        capture_output=True, timeout=30)
        require(negative_check.returncode != 0, "foreign signed identifier unexpectedly matches requirement")
        helpers = root / "Softmax.app" / "Contents" / "Helpers"
        resources = helpers.parent / "Resources"
        helpers.mkdir(parents=True)
        resources.mkdir()
        helper = helpers / "SoftmaxMCPHost"
        shutil.copy2(binary, helper)
        for name in ("mcp.catalog.v1.json", "mcp.catalog.v1.sha256"):
            shutil.copy2(catalogs / name, resources / name)
        cases = [("wrong-bearer", positive, "wrong", os.getuid(), False),
                 ("partial-bearer", positive, "partial", os.getuid(), False),
                 ("missing-bearer", positive, "missing", os.getuid(), False),
                 ("foreign-identifier", foreign, "correct", os.getuid(), False),
                 ("unhardened-same-identity", weak, "correct", os.getuid(), False),
                 ("wrong-uid", positive, "correct", os.getuid() + 1, False),
                 ("origin-relinquished-socket", positive, "retained", os.getuid(), False),
                 ("signed-peer-and-bearer", positive, "correct", os.getuid(), True)]
        for number, (label, peer, mode, uid, admitted) in enumerate(cases):
            proc, sock, token = start_helper(helper, root / f"c{number}", team, identifier, uid)
            try:
                result = subprocess.run([str(peer), str(sock), str(token), mode], capture_output=True,
                                        timeout=6, env={})
                require(result.returncode == 0, f"{label}: peer failed or timed out ({result.returncode})")
                require(result.stderr == b"", f"{label}: unexpected peer diagnostics")
                if admitted:
                    require(len(result.stdout) >= 5, "valid signed peer received no complete hello")
                    length = int.from_bytes(result.stdout[:4], "big")
                    require(length == len(result.stdout) - 4, "invalid hello framing")
                    source = io.BytesIO(result.stdout[4:])
                    hello = cbor2.CBORDecoder(source).decode()
                    require(source.read() == b"", "trailing bytes after hello")
                    require(hello["type"] == "hello", "first frame was not protocol hello")
                    require(hello["body"]["surface"] == "surface:" + "a" * 64, "wrong adapter identity")
                    require("0.2" in hello["body"]["offer"]["versions"], "wrong protocol version")
                else:
                    require(result.stdout == b"", f"{label}: protocol bytes escaped authentication")
                stop_helper(proc, sock, token, graceful=not admitted)
                print(f"PASS {label}: {'actual protocol hello and disconnect cleanup' if admitted else 'no protocol bytes and clean SIGTERM'}")
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)
        print(f"PASS native signed authentication: {len(cases)} cases; no MCP tool or external action dispatched")


if __name__ == "__main__":
    main()
