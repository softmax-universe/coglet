#!/usr/bin/env python3
"""Query live clock metadata on an existing private readiness socket.

Run on the receiver host through the existing trusted SSH supervisor channel.
No WAL opens, enrollment, runtime creation, config writes or network listeners.
"""
import argparse
import json
import os
from pathlib import Path
import secrets
import socket
import stat
import time

FIELDS = {'version', 'ok', 'challenge', 'daemon_instance', 'runtime_id',
          'instance', 'anchor', 'logical_us', 'continuous_us'}


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate JSON member')
        result[key] = value
    return result


def query(path, target, *, expect_daemon=None, expect_instance=None, timeout=1.0):
    path = Path(path)
    if not 0 < timeout <= 2:
        raise ValueError('bounded timeout required')
    if not path.is_absolute() or path.parent.resolve(strict=True) != path.parent:
        raise ValueError('canonical absolute socket required')
    parent, metadata = path.parent.stat(), path.lstat()
    if (not stat.S_ISDIR(parent.st_mode) or parent.st_uid != os.getuid()
            or stat.S_IMODE(parent.st_mode) != 0o700
            or not stat.S_ISSOCK(metadata.st_mode) or metadata.st_uid != os.getuid()
            or stat.S_IMODE(metadata.st_mode) != 0o600):
        raise ValueError('owned private readiness endpoint required')
    challenge = secrets.token_hex(32)
    request = dict(version=2, method='runtime_clock_sample', target=target,
                   challenge=challenge, expect_instance=expect_daemon)
    until = time.monotonic() + timeout
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        def budget():
            remaining = until - time.monotonic()
            if remaining <= 0:
                raise TimeoutError('runtime clock query expired')
            stream.settimeout(remaining)
        budget()
        stream.connect(str(path))
        budget()
        stream.sendall(json.dumps(request).encode() + b'\n')
        response = bytearray()
        while not response.endswith(b'\n'):
            budget()
            chunk = stream.recv(8193 - len(response))
            if not chunk:
                raise ValueError('runtime clock EOF')
            response.extend(chunk)
            if len(response) > 8192:
                raise ValueError('runtime clock reply too large')
    value = json.loads(response, object_pairs_hook=unique_object)
    if (not isinstance(value, dict) or set(value) != FIELDS
            or type(value['version']) is not int or value['version'] != 2
            or value['ok'] is not True or value['challenge'] != challenge
            or value['runtime_id'] != target):
        raise ValueError('runtime clock reply refused or mismatched')
    for field in ('daemon_instance', 'instance', 'anchor'):
        item = value[field]
        if (not isinstance(item, str) or len(item) != 64
                or any(c not in '0123456789abcdef' for c in item)):
            raise ValueError('runtime clock identity invalid')
    for field in ('logical_us', 'continuous_us'):
        if type(value[field]) is not int or not 0 <= value[field] < 1 << 64:
            raise ValueError('runtime clock integer invalid')
    if (expect_daemon is not None and value['daemon_instance'] != expect_daemon
            or expect_instance is not None and value['instance'] != expect_instance):
        raise ValueError('runtime clock instance changed')
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--socket', required=True)
    parser.add_argument('--target', required=True)
    parser.add_argument('--expect-daemon')
    parser.add_argument('--expect-instance')
    args = parser.parse_args()
    try:
        result = query(args.socket, args.target, expect_daemon=args.expect_daemon,
                       expect_instance=args.expect_instance)
    except (OSError, ValueError) as error:
        # Do not emit arbitrary remote/provider output or socket paths.
        parser.exit(2, 'live runtime clock query failed: ' + type(error).__name__ + '\n')
    print(json.dumps(result, sort_keys=True))


if __name__ == '__main__':
    main()