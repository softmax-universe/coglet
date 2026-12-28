"""``coglet-llm``'s model gateway for a Python host.

``ModelGateway`` runs the ``coglet-llm-gateway`` program as a child process and
asks it to answer ``llm.chat`` requests, with its budgets, ledger and
recordings. ``model(account)`` is a ``model`` for ``seat.SeatHost``.

Build the program with
``cargo build --release -p coglet-llm --bin coglet-llm-gateway``.
"""
import contextlib
import json
import os
import subprocess
import threading
from collections.abc import Callable, Mapping

from .surface import Rejection

__all__ = ['GatewayError', 'ModelGateway']


class GatewayError(RuntimeError):
    """The gateway refused its configuration or a command, or it ended."""


class ModelGateway:
    """One gateway process.

    ``config`` has ``ledger`` (the SQLite file), ``budget`` (micro-units that
    each account may spend) and ``models``, by the name a guest asks for. See
    ``crates/coglet-llm/README.md``. Keys are read by the program from the
    environment variables that ``config`` names, taken from ``env`` or else
    from this process.

    Calls are made one at a time. Hosts that want several at once open several
    gateways on the same ledger.
    """
    def __init__(self, program: str | os.PathLike, config: Mapping,
                 env: Mapping[str, str] | None = None):
        self._lock = threading.Lock()
        self._close_lock = threading.Lock()
        self._closed = threading.Event()
        self._process = subprocess.Popen(
            [os.path.abspath(program)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            env=None if env is None else dict(env), encoding='utf-8')
        try:
            self._ask(dict(config) | {'ledger': os.fspath(config['ledger'])})
        except BaseException:
            self.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def _close_pipes(self):
        # Only the command-lock owner touches the buffered Python streams.
        with contextlib.suppress(OSError):
            self._process.stdin.close()
        self._process.stdout.close()

    def close(self) -> None:
        """Stop and reap the child, interrupting any outstanding command.

        An interrupted provider operation has an unknown outcome. Its durable
        reservation/recording is left alone; shutdown never retries a request.
        """
        self._closed.set()
        with self._close_lock:
            idle = self._lock.acquire(blocking=False)
            try:
                if idle:
                    with contextlib.suppress(OSError):
                        self._process.stdin.close()
                else:
                    # Closing a buffered pipe could itself wait behind readline
                    # or a blocked write. Signal the child without touching it.
                    self._process.terminate()
                try:
                    self._process.wait(timeout=0.25)
                except subprocess.TimeoutExpired:
                    self._process.terminate()
                    try:
                        self._process.wait(timeout=0.25)
                    except subprocess.TimeoutExpired:
                        self._process.kill()
                        self._process.wait(timeout=1)
            finally:
                if idle or self._lock.acquire(blocking=False):
                    self._close_pipes()
                    self._lock.release()
                # Otherwise the interrupted command closes its own pipes.

    def _ask(self, command):
        line = json.dumps(command, allow_nan=False, separators=(',', ':'))
        if self._closed.is_set():
            raise GatewayError('the gateway is closed')
        try:
            with self._lock:
                if self._closed.is_set():
                    raise GatewayError('the gateway is closed')
                try:
                    self._process.stdin.write(line + '\n')
                    self._process.stdin.flush()
                    answer = self._process.stdout.readline()
                except BrokenPipeError:
                    answer = ''
                except BaseException:
                    # An answer left unread would be taken for the next command's.
                    self._closed.set()
                    self._process.kill()
                    self._process.wait(timeout=1)
                    raise
                if self._closed.is_set():
                    raise GatewayError(
                        'the gateway is closed; interrupted operation outcome is unknown')
        finally:
            # Check only AFTER releasing the command lock: close() either gets
            # that lock itself, or an owner that releases it after shutdown
            # takes this path (including commands rejected above). Checking
            # before release would leave a gap in the cleanup handoff.
            if self._closed.is_set() and self._lock.acquire(blocking=False):
                try:
                    self._close_pipes()
                finally:
                    self._lock.release()
        if not answer:
            raise GatewayError('the gateway ended')
        answer = json.loads(answer)
        if 'error' in answer:
            raise GatewayError(answer['error'])
        return answer

    def ask(self, account: str, request: Mapping) -> dict:
        """Answer an ``abi::llm-request`` and return the reply's output.

        A failed reply raises ``Rejection``. ``account`` is a ``coglet:`` id
        that pays for the call and owns its recording. Request ids are unique
        within it: asking again returns the recorded reply without a call.
        """
        reply = self._ask({'coglet': account, 'request': dict(request)})['reply']
        if reply['status'] != 'succeeded':
            raise Rejection(reply['error']['code'], reply['error']['message'])
        return reply['output']

    def model(self, account: str) -> Callable[[dict], dict]:
        """The ``model`` argument of a ``SeatHost`` that pays from ``account``."""
        return lambda request: self.ask(account, request)

    def ledger(self, account: str) -> dict:
        """``budget``, ``spent`` and ``reserved`` of an account, in micro-units."""
        return self._ask({'coglet': account})['ledger']
