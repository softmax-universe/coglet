"""Shutdown proofs using owned local children, without a provider or Rust build."""
import json
import os
import sys
import threading
import time

import pytest

from coglet_surface.gateway import GatewayError, ModelGateway


@pytest.fixture
def child(tmp_path):
    def start(mode):
        program = tmp_path / 'gateway'
        program.write_text(f'#!{sys.executable}\n' + '''
import json, pathlib, signal, sys, time
mode, root = sys.argv[0], pathlib.Path(__file__).parent
settings = json.loads(sys.stdin.readline())
mode = settings['mode']
if mode != 'normal':
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
print('{}', flush=True)
for line in sys.stdin:
    with (root / 'commands').open('a') as log:
        log.write(line)
    command = json.loads(line)
    if mode == 'held':
        (root / 'held').touch()
        while True:
            time.sleep(1)
    print(json.dumps({'ledger': {'budget': 10, 'spent': 0, 'reserved': 0}}), flush=True)
if mode != 'normal':
    (root / 'eof').touch()
    while True:
        time.sleep(1)
''')
        program.chmod(0o700)
        return ModelGateway(program, {'ledger': tmp_path / 'ledger', 'mode': mode})
    return start


def await_file(path):
    deadline = time.monotonic() + 3
    while not path.exists():
        assert time.monotonic() < deadline, f'child did not reach {path.name}'
        time.sleep(0.005)


def launch(fn):
    errors = []

    def run():
        try:
            fn()
        except BaseException as error:  # noqa: BLE001 - report thread failures to the test
            errors.append(error)
    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    return thread, errors


def joined(job):
    thread, errors = job
    thread.join(timeout=3)
    assert not thread.is_alive(), 'gateway operation did not finish within 3 seconds'
    return errors


def reaped(gateway):
    assert gateway._process.returncode is not None
    if sys.platform == 'linux':
        with pytest.raises(ChildProcessError):
            os.waitpid(gateway._process.pid, os.WNOHANG)
    assert gateway._process.stdin.closed
    assert gateway._process.stdout.closed


def cleanup(gateway):
    # Keep a failing assertion from leaving a fake child behind.
    if gateway._process.poll() is None:
        gateway._process.kill()
        gateway._process.wait(timeout=2)


def test_close_interrupts_response_and_rejects_queued_commands(child, tmp_path):
    gateway = child('held')
    try:
        caller = launch(lambda: gateway.ask('account', {'id': 'original'}))
        await_file(tmp_path / 'held')
        queued = launch(lambda: gateway.ledger('queued'))
        closers = [launch(gateway.close) for _ in range(2)]
        for closer in closers:
            assert joined(closer) == []
        errors = joined(caller)
        assert len(errors) == 1
        assert isinstance(errors[0], GatewayError)
        assert 'closed' in str(errors[0]) and 'unknown' in str(errors[0])
        errors = joined(queued)
        assert len(errors) == 1 and isinstance(errors[0], GatewayError)
        assert 'closed' in str(errors[0])
        assert [json.loads(line) for line in (tmp_path / 'commands').read_text().splitlines()] == [
            {'coglet': 'account', 'request': {'id': 'original'}}]
        gateway.close()
        with pytest.raises(GatewayError, match='closed'):
            gateway.ledger('later')
        reaped(gateway)
    finally:
        cleanup(gateway)


@pytest.mark.parametrize('pause_at', ['exit', 'entry'])
def test_single_close_hands_off_pipe_cleanup_at_lock_boundary(child, pause_at):
    gateway = child('normal')
    reached = threading.Event()
    resume = threading.Event()

    class PausedLock:
        """Hold the real lock across the exact command/close handoff gap."""
        def __init__(self):
            self.lock = threading.Lock()

        def acquire(self, **kwargs):
            return self.lock.acquire(**kwargs)

        def release(self):
            self.lock.release()

        def pause(self):
            reached.set()
            assert resume.wait(timeout=3), 'test did not release command lock'

        def __enter__(self):
            self.acquire()
            if pause_at == 'entry':
                self.pause()
            return self

        def __exit__(self, *_):
            try:
                if pause_at == 'exit':
                    # The old in-lock cleanup check has already run here.
                    self.pause()
            finally:
                self.release()

    gateway._lock = PausedLock()
    try:
        caller = launch(lambda: gateway.ledger('account'))
        assert reached.wait(timeout=3)
        assert not gateway._closed.is_set()
        assert joined(launch(gateway.close)) == []
        assert gateway._process.returncode is not None
        # close cannot touch buffered streams while the command owns them.
        assert not gateway._process.stdin.closed
        assert not gateway._process.stdout.closed
        resume.set()
        errors = joined(caller)
        if pause_at == 'entry':
            assert len(errors) == 1 and isinstance(errors[0], GatewayError)
            assert 'closed' in str(errors[0])
        else:
            assert errors == []
        # No second close: the exiting owner must complete the handoff.
        reaped(gateway)
    finally:
        resume.set()
        cleanup(gateway)


def test_close_kills_child_that_ignores_eof_and_term(child, tmp_path):
    gateway = child('ignore-eof')
    try:
        assert joined(launch(gateway.close)) == []
        assert (tmp_path / 'eof').exists()
        reaped(gateway)
        assert joined(launch(gateway.close)) == []
        reaped(gateway)
    finally:
        cleanup(gateway)


def test_interrupted_reader_reaps_child_and_closes_gateway(child, monkeypatch):
    gateway = child('normal')
    try:
        def interrupted():
            raise KeyboardInterrupt
        monkeypatch.setattr(gateway._process.stdout, 'readline', interrupted)
        with pytest.raises(KeyboardInterrupt):
            gateway.ledger('account')
        reaped(gateway)
        with pytest.raises(GatewayError, match='closed'):
            gateway.ledger('account')
        gateway.close()
    finally:
        cleanup(gateway)


@pytest.mark.parametrize('raises', [False, True])
def test_context_manager_and_repeated_close(child, raises):
    gateway = child('normal')
    try:
        def use():
            with gateway:
                assert gateway.ledger('account') == {'budget': 10, 'spent': 0, 'reserved': 0}
                if raises:
                    raise ValueError('body failed')
        errors = joined(launch(use))
        if raises:
            assert len(errors) == 1 and str(errors[0]) == 'body failed'
        else:
            assert errors == []
        reaped(gateway)
        assert joined(launch(gateway.close)) == []
        with pytest.raises(GatewayError, match='closed'):
            gateway.ask('account', {})
    finally:
        cleanup(gateway)
