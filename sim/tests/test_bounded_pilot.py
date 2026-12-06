"""Small compiled guest acquisition, not production authority or M3 acceptance."""
import json
import os
from hashlib import sha256
from pathlib import Path
import subprocess
import sys
import signal
from unittest.mock import patch

import pytest
from coglet_sim.evaluation import C, ROOT
from test_evaluation_bundle import files_for

TOOLS = ('COGLET_SANDBOX_DAEMON', 'COGLET_SANDBOX_PROOF', 'COGLET_BOUNDED_PILOT')


def run_owned(command, timeout=60):
    child = subprocess.Popen(command, start_new_session=True)
    try:
        # WNOWAIT retains PID/group custody until cleanup, including success.
        import time
        deadline = time.monotonic() + timeout
        while os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is None:
            if time.monotonic() >= deadline:
                raise subprocess.TimeoutExpired(command, timeout)
            time.sleep(.01)
    finally:
        os.killpg(child.pid, signal.SIGKILL)
        status = child.wait()
    if status:
        raise subprocess.CalledProcessError(status, command)


def _descendant_terminated(stat_path: Path) -> bool:
    try:
        return stat_path.read_text().rsplit(') ', 1)[1][0] == 'Z'
    except (FileNotFoundError, ProcessLookupError):
        return True


def test_descendant_terminated(tmp_path):
    stat = tmp_path / 'stat'
    assert _descendant_terminated(stat) is True
    stat.write_text('123 (python) Z ...')
    assert _descendant_terminated(stat) is True
    stat.write_text('123 (python) S ...')
    assert _descendant_terminated(stat) is False
    with patch.object(Path, 'read_text', side_effect=ProcessLookupError(3, 'No such process')):
        assert _descendant_terminated(stat) is True


@pytest.mark.skipif(sys.platform != 'linux', reason='Linux process custody; no native Mac proof')
def test_owned_caller_timeout_kills_descendant(tmp_path):
    import time
    marker = tmp_path / 'pid'
    code = ("import pathlib, subprocess, sys, time; "
            "p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']); "
            "pathlib.Path(sys.argv[1]).write_text(str(p.pid)); time.sleep(60)")
    with pytest.raises(subprocess.TimeoutExpired):
        run_owned([sys.executable, '-c', code, str(marker)], timeout=1)
    stat = Path(f'/proc/{int(marker.read_text())}/stat')
    for _ in range(100):
        if _descendant_terminated(stat):
            break
        time.sleep(.01)
    else:
        pytest.fail('caller timeout left executing descendant')


@pytest.mark.skipif(not all(os.environ.get(k) for k in TOOLS), reason='compiled bounded guest/native tools required')
@pytest.mark.parametrize('world,minimum,passed', [('gridbot', 1, True), ('cartpole', 17, False)])
def test_compiled_bounded_pilot_native_world_and_replay(tmp_path, world, minimum, passed):
    wasm = Path(os.environ[TOOLS[2]]).read_bytes()
    assert len(wasm) <= 65536
    files = files_for(wasm, world)
    manifest = json.loads(bytes.fromhex(files['manifest.json']))
    manifest['budgets']['memory_pages'] = 2
    files['manifest.json'] = json.dumps(manifest, sort_keys=True).encode().hex()
    request = dict(version=1, code_files=files, coglet=C, world=world, seed=42,
                   max_steps=16, minimum_actions=minimum,
                   daemon=os.environ[TOOLS[0]], proof=os.environ[TOOLS[1]])
    raw = json.dumps(request, sort_keys=True).encode()
    request_path = tmp_path / 'request.json'
    request_path.write_bytes(raw)
    output = tmp_path / 'acquired'
    output.mkdir()
    run_owned([sys.executable, '-I', '-B',
                    str(ROOT / 'sim/coglet_sim/native_operator.py'),
                    str(request_path), str(output)])
    acquired = json.loads((output / 'result.json').read_bytes())
    assert acquired['request_sha256'] == sha256(raw).hexdigest()
    assert acquired['archive_sha256'] == sha256((output / 'archive.json').read_bytes()).hexdigest()
    report = acquired['result']
    assert report['passed'] is passed
    assert report['acquisition'] == 'complete-code'
    assert report['independent_guest_reexecution'] is True
    if not passed:
        assert report['failure'] == 'minimum_actions'
