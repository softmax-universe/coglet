"""Complete-code acquisition is exact unsigned input, never production authority."""
from copy import deepcopy
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess

import pytest
from coglet_surface.codec import decode_profile, encode_profile
from coglet_sim.code_bundle import CodeBundle
from coglet_sim.evaluation import C, NativeTools, evaluate, setup

WASM = b'\0asm\x01\0\0\0'
TOOLS = ('COGLET_SANDBOX_DAEMON', 'COGLET_SANDBOX_PROOF', 'COGLET_SANDBOX_WASM')


def files_for(wasm=WASM, world='cartpole'):
    fixture = setup(wasm, world)
    files = {p.removeprefix('/code/'): raw for p, raw in fixture['initial_files'].items()
             if p.startswith('/code/')}
    files['manifest.json'] = json.dumps(fixture['manifest'], indent=2).encode().hex()
    # Retain all of these exact bytes, including unknown, non-executable files.
    files['share/caf\u00e9'] = '00ff80'
    files['share/nested/config'] = b'{"no":"substitution"}'.hex()
    return files


def test_bundle_snapshots_exact_files_manifest_budgets_and_provenance():
    files = files_for()
    before = deepcopy(files)
    bundle = CodeBundle(files)
    files['bin/step.wasm'] = '00'
    manifest = bundle.manifest()
    manifest['budgets']['compute'] = 1
    config = bundle.setup(setup(WASM, 'gridbot'), WASM, C)
    assert bundle.files() == before
    assert config['initial_files'] == {'/code/' + p: raw for p, raw in before.items()}
    assert config['manifest'] == json.loads(bytes.fromhex(before['manifest.json']))
    assert config['inputs']['budgets'] == config['manifest']['budgets']
    assert config['manifest']['subscriptions'] == ['sim.cartpole_state']
    assert config['initial_files']['/code/build/provenance.cbor'] == before['build/provenance.cbor']
    assert '/data/count' not in config['initial_files']
    assert bundle.identity()['manifest_sha256'] == sha256(bytes.fromhex(before['manifest.json'])).hexdigest()
    assert bundle.identity()['manifest_cbor_sha256'] == sha256(encode_profile(config['manifest'])).hexdigest()


def test_complete_tree_identity_matches_independent_git_sha256_oracle(tmp_path):
    files = files_for()
    subprocess.run(['git', 'init', '-q', '--object-format=sha256', str(tmp_path)], check=True)
    for path, raw in files.items():
        target = tmp_path / 'code' / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(bytes.fromhex(raw))
        target.chmod(0o644)
    subprocess.run(['git', '-C', str(tmp_path), '-c', 'core.autocrlf=false', 'add', '--all'], check=True)
    expected = subprocess.check_output(['git', '-C', str(tmp_path), 'write-tree'], text=True).strip()
    assert CodeBundle(files).identity()['code_tree'] == expected
    assert CodeBundle(dict(reversed(list(files.items())))).identity()['code_tree'] == expected
    changed = {**files, 'share/extra': ''}
    assert CodeBundle(changed).identity()['code_tree'] != expected


@pytest.mark.parametrize('path', ['/code/x', '../x', 'a/../b', 'a//b', 'a/.GIT/x', 'a\\b', 'a\x00b', 'a/', '/'.join(['a'] * 65)])
def test_bundle_refuses_unsafe_paths(path):
    with pytest.raises(ValueError, match='path'):
        CodeBundle({**files_for(), path: '00'})


@pytest.mark.parametrize('first,second', [('a', 'a/b'), ('a/b', 'a')])
def test_bundle_refuses_file_directory_collisions(first, second):
    with pytest.raises(ValueError, match='collision'):
        CodeBundle({**files_for(), first: '', second: ''})


@pytest.mark.parametrize('raw', ['0', 'AA', '00 ff', 'xx', None])
def test_bundle_refuses_noncanonical_bytes(raw):
    with pytest.raises(ValueError, match='hex'):
        CodeBundle({**files_for(), 'share/x': raw})


@pytest.mark.parametrize('name', ['manifest.json', 'bin/step.wasm'])
def test_bundle_requires_complete_required_files(name):
    files = files_for()
    del files[name]
    with pytest.raises(ValueError, match='requires'):
        CodeBundle(files)


def test_bundle_bounds_entries_and_decoded_bytes(monkeypatch):
    import coglet_sim.code_bundle as module
    files = files_for()
    monkeypatch.setattr(module, 'MAX_FILES', len(files) - 1)
    with pytest.raises(ValueError, match='bounded'):
        CodeBundle(files)
    monkeypatch.setattr(module, 'MAX_FILES', len(files))
    total = sum(len(raw) // 2 for raw in files.values())
    monkeypatch.setattr(module, 'MAX_BYTES', total)
    CodeBundle(files)
    monkeypatch.setattr(module, 'MAX_BYTES', total - 1)
    with pytest.raises(ValueError, match='large'):
        CodeBundle(files)


@pytest.mark.parametrize('manifest', [b'{"id":1,"id":2}', b'{"n":NaN}', b'{"budgets":{"x":1,"x":2}}'])
def test_bundle_refuses_ambiguous_manifest(manifest):
    with pytest.raises(ValueError):
        CodeBundle({**files_for(), 'manifest.json': manifest.hex()})


@pytest.mark.parametrize('wasm,coglet', [(WASM + b'x', C), (WASM, 'coglet:' + 'e' * 64)])
def test_bundle_identity_mismatch_refuses_before_any_daemon(tmp_path, wasm, coglet):
    with pytest.raises(ValueError, match='mismatch'):
        evaluate(tmp_path, None, wasm, world='cartpole', seed=42,
                 coglet=coglet, code_files=files_for())
    assert list(tmp_path.iterdir()) == []


@pytest.mark.skipif(not all(os.environ.get(k) for k in TOOLS), reason='native tools required')
@pytest.mark.parametrize('world,minimum,passed', [('gridbot', 1, True), ('cartpole', 17, False)])
def test_native_complete_bundle_preserves_code_and_manifest_in_replayed_archive(tmp_path, world, minimum, passed):
    tools = NativeTools(Path(os.environ[TOOLS[0]]), Path(os.environ[TOOLS[1]]))
    wasm = Path(os.environ[TOOLS[2]]).read_bytes()
    files = files_for(wasm, world)
    archive = tmp_path / 'archive.json'
    report = evaluate(tmp_path, tools, wasm, world=world, seed=42,
                      max_steps=16, minimum_actions=minimum, archive=archive, code_files=files)
    assert report['acquisition'] == 'complete-code'
    assert report['passed'] is passed
    assert report['independent_guest_reexecution'] is True
    assert report['rewritten_sha256'] == sha256(wasm).hexdigest()
    assert report['code_tree'] == CodeBundle(files).identity()['code_tree']
    retained = json.loads(archive.read_text())
    assert {p.removeprefix('/code/'): v for p, v in retained['initial_files'].items()
            if p.startswith('/code/')} == files
    manifest = decode_profile(bytes.fromhex(retained['blobs'][retained['manifest_hash']]))
    assert manifest == json.loads(bytes.fromhex(files['manifest.json']))
    assert report['manifest_sha256'] == sha256(bytes.fromhex(files['manifest.json'])).hexdigest()
    assert report['manifest_cbor_sha256'] == sha256(encode_profile(manifest)).hexdigest()
    if not passed:
        assert report['failure'] == 'minimum_actions'
