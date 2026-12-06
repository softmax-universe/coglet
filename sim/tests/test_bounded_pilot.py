"""Small compiled guest acquisition, not production authority or M3 acceptance."""
import json
import os
from hashlib import sha256
from pathlib import Path
import subprocess
import sys

import pytest
from coglet_sim.evaluation import C, ROOT
from test_evaluation_bundle import files_for

TOOLS = ('COGLET_SANDBOX_DAEMON', 'COGLET_SANDBOX_PROOF', 'COGLET_BOUNDED_PILOT')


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
    subprocess.run([sys.executable, '-I', '-B',
                    str(ROOT / 'sim/coglet_sim/native_operator.py'),
                    str(request_path), str(output)], check=True, timeout=60)
    acquired = json.loads((output / 'result.json').read_bytes())
    assert acquired['request_sha256'] == sha256(raw).hexdigest()
    assert acquired['archive_sha256'] == sha256((output / 'archive.json').read_bytes()).hexdigest()
    report = acquired['result']
    assert report['passed'] is passed
    assert report['acquisition'] == 'complete-code'
    assert report['independent_guest_reexecution'] is True
    if not passed:
        assert report['failure'] == 'minimum_actions'
