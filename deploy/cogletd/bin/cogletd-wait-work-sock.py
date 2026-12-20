#!/usr/bin/env python3
"""Wait only for the Work adapter explicitly configured in trusted hub policy.

This is startup ordering, not authenticated runtime readiness. The hub still
validates socket ancestry/ownership, SO_PEERCRED, grants and negotiation itself.
Never connect here: the Work listener admits the real hub's single connection.
"""
import argparse
import json
from pathlib import Path
import stat
import sys
import time

MAX_CONFIG_BYTES = 1 << 20


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate configuration key")
        result[key] = value
    return result


def configured_work(config):
    with Path(config).open("rb") as source:
        raw = source.read(MAX_CONFIG_BYTES + 1)
    if len(raw) > MAX_CONFIG_BYTES:
        raise ValueError("configuration too large")
    policy = json.loads(raw, object_pairs_hook=unique_object)
    if not isinstance(policy, dict):
        raise ValueError("expected hub policy object")
    work = policy.get("work_adapter")
    if work is None:
        return None
    if not isinstance(work, dict):
        raise ValueError("expected Work adapter object")
    socket = work.get("socket")
    uid = work.get("runtime_uid")
    if (not isinstance(socket, str) or not socket.startswith("/")
            or "\x00" in socket or any(p in (".", "..") for p in socket.split("/"))):
        raise ValueError("invalid Work socket path")
    if type(uid) is not int or not 0 <= uid <= 0xFFFFFFFF:
        raise ValueError("invalid Work runtime UID")
    return Path(socket), uid


def wait_for_work(config, timeout=15.0):
    work = configured_work(config)
    if work is None:
        return  # Router-only policy: no Work dependency to satisfy.
    socket, uid = work
    deadline = time.monotonic() + timeout
    while True:
        try:
            node = socket.lstat()
        except FileNotFoundError:
            pass
        else:
            if not stat.S_ISSOCK(node.st_mode) or node.st_uid != uid:
                raise ValueError("Work socket has invalid type or owner")
            return
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("configured Work socket did not appear")
        time.sleep(min(0.05, remaining))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", default="/etc/cogletd/hub.json")
    args = parser.parse_args()
    try:
        wait_for_work(args.config)
    except (OSError, ValueError) as error:
        # Do not render policy bytes, paths, or arbitrary parser exception text.
        print("cogletd-work pre-start refused: " + type(error).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
