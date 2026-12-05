"""Small compiled guest acquisition, not production authority or M3 acceptance."""
import json
import os
from pathlib import Path

import pytest
from coglet_sim.evaluation import NativeTools, evaluate
from test_evaluation_bundle import files_for

TOOLS = ('COGLET_SANDBOX_DAEMON', 'COGLET_SANDBOX_PROOF', 'COGLET_BOUNDED_PILOT')


@pytest.mark.skipif(not all(os.environ.get(k) for k in TOOLS), reason='compiled bounded guest/native tools required')
@pytest.mark.parametrize('world,minimum,passed', [('gridbot', 1, True), ('cartpole', 17, False)])
def test_compiled_bounded_pilot_native_world_and_replay(tmp_path, world, minimum, passed):
    tools = NativeTools(Path(os.environ[TOOLS[0]]), Path(os.environ[TOOLS[1]]))
    wasm = Path(os.environ[TOOLS[2]]).read_bytes()
    assert len(wasm) <= 65536
    files = files_for(wasm, world)
    manifest = json.loads(bytes.fromhex(files['manifest.json']))
    manifest['budgets']['memory_pages'] = 2
    files['manifest.json'] = json.dumps(manifest, sort_keys=True).encode().hex()
    report = evaluate(tmp_path, tools, wasm, world=world, seed=42, max_steps=16,
                      minimum_actions=minimum, code_files=files, archive=tmp_path / 'archive.json')
    assert report['passed'] is passed
    assert report['acquisition'] == 'complete-code'
    assert report['independent_guest_reexecution'] is True
    if not passed:
        assert report['failure'] == 'minimum_actions'
