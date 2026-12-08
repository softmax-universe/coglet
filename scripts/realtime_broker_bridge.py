#!/usr/bin/env python3
"""Linux-only host accessor for the two reviewed Realtime inference scopes.

No arbitrary command/scope interface. Run under the already enrolled broker
owner, behind a systemd-owned Unix socket; authenticate both endpoints by UID.
Provider keys exist only in bounded private IPC and the authorized hub process.
"""
import argparse
import os
import selectors
import signal
import socket
import struct
import subprocess
import sys
import time

MAX_KEY = 16384
TIMEOUT = 8.0
REASON = "coglet authorized realtime token mint"
READ_ENV = "import os,sys; sys.stdout.write(os.environ[sys.argv[1]])"
BINDINGS = {"openai.inference": "OPENAI_API_KEY", "gemini.inference": "GEMINI_API_KEY"}
SOCKET = "/run/coglet-realtime-broker/access.sock"


def peer_uid(connection):
    return struct.unpack("3i", connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]


def valid_key(data):
    return 0 < len(data) <= MAX_KEY and all(33 <= b <= 126 for b in data)


def acquire(broker, scope, timeout=TIMEOUT, connection=None, deadline=None):
    """Bound output and the whole child group, even after its parent exits."""
    if scope not in BINDINGS:
        return b""
    deadline = min(time.monotonic() + timeout, deadline or float("inf"))
    if time.monotonic() >= deadline or (connection is not None and not live(connection)):
        return b""
    child = subprocess.Popen(
        [broker, "exec", "--scope", scope, "--reason", REASON, "--",
         "/usr/bin/python3", "-I", "-c", READ_ENV, BINDINGS[scope]],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, start_new_session=True,
        # Never accidentally reuse a provider key inherited by the service.
        env={k: v for k, v in os.environ.items() if k not in BINDINGS.values()},
    )
    assert child.stdout is not None
    data = bytearray()
    try:
        os.set_blocking(child.stdout.fileno(), False)
        with selectors.DefaultSelector() as poll:
            poll.register(child.stdout, selectors.EVENT_READ)
            if connection is not None:
                poll.register(connection, selectors.EVENT_READ)
            eof = False
            while time.monotonic() < deadline:
                ready = poll.select(min(.02, max(0, deadline - time.monotonic())))
                if any(key.fileobj is connection for key, _ in ready):
                    return b""
                if eof:
                    status = child.poll()
                    if status is not None:
                        return bytes(data) if status == 0 and valid_key(data) and (connection is None or live(connection)) else b""
                    continue
                if not ready:
                    continue
                chunk = os.read(child.stdout.fileno(), 4096)
                if not chunk:
                    eof = True
                    poll.unregister(child.stdout)
                    continue
                data.extend(chunk)
                if len(data) > MAX_KEY:
                    return b""
        return b""
    finally:
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        child.wait()
        child.stdout.close()


def live(connection):
    # Request bytes are fully consumed. Any readability is EOF/cancellation or
    # prohibited extra input; the client keeps its write half open until done.
    with selectors.DefaultSelector() as poll:
        poll.register(connection, selectors.EVENT_READ)
        return not poll.select(0)


def handle(connection, allowed_uid, broker, timeout=TIMEOUT):
    """Closed scope plus same-host absolute deadline, including queue wait."""
    with connection:
        connection.settimeout(min(timeout, 1.0))
        if peer_uid(connection) != allowed_uid:
            return
        request = bytearray()
        receive_deadline = time.monotonic() + min(timeout, 1.0)
        while len(request) < 9:
            connection.settimeout(max(.001, receive_deadline - time.monotonic()))
            part = connection.recv(10 - len(request))
            if not part or time.monotonic() >= receive_deadline:
                return
            request.extend(part)
        if len(request) != 9:
            return
        scope = {b"O": "openai.inference", b"G": "gemini.inference"}.get(bytes(request[:1]))
        deadline = struct.unpack("!Q", request[1:])[0] / 1_000_000_000
        if scope is None or not live(connection) or deadline <= time.monotonic():
            return
        key = acquire(broker, scope, timeout, connection, deadline)
        if key and live(connection):
            connection.settimeout(min(1.0, max(.001, deadline - time.monotonic())))
            connection.sendall(key)


def client(arguments, path=SOCKET, server_uid=None):
    """Exact BrokerSecretStore argv compatibility, not a generic broker proxy."""
    if server_uid is None:
        # systemd PID1 creates/listens; SocketUser controls pathname ownership,
        # not SO_PEERCRED. The listener lives in a root-controlled directory.
        server_uid = 0
    scope = None
    for candidate, env in BINDINGS.items():
        if arguments == ["exec", "--scope", candidate, "--reason", REASON, "--",
                         "/usr/bin/python3", "-I", "-c", READ_ENV, env]:
            scope = candidate
    if scope is None:
        return b""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.settimeout(TIMEOUT + 1)
        connection.connect(path)
        if peer_uid(connection) != server_uid:
            return b""
        deadline = time.monotonic() + TIMEOUT
        connection.sendall((b"O" if scope == "openai.inference" else b"G") +
                           struct.pack("!Q", int(deadline * 1_000_000_000)))
        data = bytearray()
        while time.monotonic() < deadline:
            connection.settimeout(max(0.001, deadline - time.monotonic()))
            chunk = connection.recv(4096)
            if not chunk:
                return bytes(data) if valid_key(data) else b""
            data.extend(chunk)
            if len(data) > MAX_KEY:
                return b""
    return b""


def main():
    if sys.argv[1:2] == ["serve"]:
        parser = argparse.ArgumentParser()
        parser.add_argument("serve")
        parser.add_argument("--peer-uid", type=int, required=True)
        parser.add_argument("--broker", required=True)
        options = parser.parse_args()
        if (not os.path.isabs(options.broker) or
                os.environ.get("LISTEN_PID") != str(os.getpid()) or
                os.environ.get("LISTEN_FDS") != "1"):
            return 1
        with socket.socket(fileno=3) as listener:
            if listener.family != socket.AF_UNIX or listener.type != socket.SOCK_STREAM:
                return 1
            # Sequential requests bound active broker processes to exactly one.
            while True:
                connection, _ = listener.accept()
                try:
                    handle(connection, options.peer_uid, options.broker)
                except (OSError, subprocess.SubprocessError):
                    # Never log broker output, key bytes or arbitrary exception text.
                    pass
    else:
        try:
            key = client(sys.argv[1:])
            if key:
                sys.stdout.buffer.write(key)
                return 0
        except (OSError, KeyError):
            pass
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
