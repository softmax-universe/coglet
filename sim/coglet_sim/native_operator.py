"""Trusted-local unsigned acquisition, never gate or build authority.

Run with ``python -I /absolute/repo/sim/coglet_sim/native_operator.py REQUEST OUTPUT_DIR``.
The host must preburn the candidate and pin source/tool identities before invocation.
"""
from hashlib import sha256
import json
import os
import signal
import threading
from pathlib import Path
import re
import sys

# Isolated Python intentionally ignores PYTHONPATH and the script directory.
ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / 'sim'), str(ROOT / 'sdk' / 'surface-python')]

from coglet_sim.code_bundle import CodeBundle
from coglet_sim import evaluation


FIELDS = frozenset(('version', 'code_files', 'coglet', 'world', 'seed',
                    'max_steps', 'minimum_actions', 'daemon', 'proof'))


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate request key: ' + key)
        result[key] = value
    return result


def _constant(value):
    raise ValueError('non-JSON number: ' + value)


def validate_request(raw):
    """Parse exact UTF-8 bytes; snapshot the complete map before native work."""
    request = json.loads(raw.decode('utf-8'), object_pairs_hook=_object,
                         parse_constant=_constant)
    if type(request) is not dict or set(request) != FIELDS:
        raise ValueError('request must contain exactly the version 1 fields')
    if type(request['version']) is not int or request['version'] != 1:
        raise ValueError('version must be integer 1')
    coglet = request['coglet']
    if type(coglet) is not str or not re.fullmatch(r'coglet:[0-9a-f]{64}', coglet):
        raise ValueError('canonical coglet identifier required')
    if type(request['world']) is not str or request['world'] not in ('gridbot', 'cartpole'):
        raise ValueError('unknown world')
    if type(request['seed']) is not int or not 0 <= request['seed'] < 2**64:
        raise ValueError('u64 seed required')
    if type(request['max_steps']) is not int or not 1 <= request['max_steps'] <= 1024:
        raise ValueError('bounded max_steps required')
    if type(request['minimum_actions']) is not int or request['minimum_actions'] < 1:
        raise ValueError('positive minimum_actions required')
    for name in ('daemon', 'proof'):
        value = request[name]
        if type(value) is not str or not value or '\0' in value or not Path(value).is_absolute():
            raise ValueError(name + ' must be an absolute executable path')
    tools = evaluation.NativeTools(Path(request['daemon']), Path(request['proof']))
    bundle = CodeBundle(request['code_files'])
    if bundle.manifest().get('id') != coglet:
        raise ValueError('bundle coglet mismatch')
    return request, bundle, tools


def acquire(request_path, output_dir):
    """Run exactly once; publish a report only after archive acquisition succeeds.

    Native scratch remains under the runtime-owned TMPDIR. OUTPUT_DIR is an
    existing empty directory for retained logs, independent archive and report.
    A failed run may retain diagnostics but must not be reused or retried here.
    """
    if not __debug__:
        raise RuntimeError('optimized interpreter unsupported')
    raw = Path(request_path).read_bytes()
    request, bundle, tools = validate_request(raw)
    output = Path(output_dir)
    if not output.is_dir() or any(output.iterdir()):
        raise ValueError('output directory must exist and be empty')
    archive = output / 'archive.json'
    files = bundle.files()
    result = evaluation.evaluate(
        output, tools, bytes.fromhex(files['bin/step.wasm']),
        world=request['world'], seed=request['seed'], max_steps=request['max_steps'],
        minimum_actions=request['minimum_actions'], coglet=request['coglet'],
        archive=archive, code_files=files)
    report = dict(version=1, request_sha256=sha256(raw).hexdigest(), result=result,
                  archive_sha256=sha256(archive.read_bytes()).hexdigest())
    # Exclusive creation prevents overwriting a report unexpectedly produced by
    # the evaluator. No caller-supplied result or archive is ever consumed.
    with (output / 'result.json').open('x', encoding='utf-8') as stream:
        json.dump(report, stream, sort_keys=True, allow_nan=False)
        stream.write('\n')
    return report


def _watch_supervisor(fd):
    """Host-owned EOF pipe: kill the private acquisition group on parent death.

    This is lifecycle containment only, not a basis transport or authority API.
    The parent alone keeps the write end; descendants receive no write handle.
    """
    if os.getpgrp() != os.getpid() or fd < 3:
        raise ValueError('supervised helper must own its private process group')
    os.fstat(fd)
    os.set_inheritable(fd, False)

    def watch():
        try:
            os.read(fd, 1)
        finally:
            os.killpg(os.getpgrp(), signal.SIGKILL)

    threading.Thread(target=watch, daemon=True, name='native-supervisor').start()


def main(argv=None):
    args = sys.argv[1:] if argv is None else argv
    if len(args) == 3 and args[2] == '--supervisor-fd=123':
        _watch_supervisor(123)
        args = args[:2]
    if len(args) != 2:
        print('usage: native_operator.py REQUEST OUTPUT_DIR', file=sys.stderr)
        return 2
    try:
        acquire(*args)
    except Exception as error:
        print(f'native acquisition failed: {type(error).__name__}: {error}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
