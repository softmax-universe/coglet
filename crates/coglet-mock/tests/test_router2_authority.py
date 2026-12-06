"""Independent signer/authority inventory controls; live qualification is the wire suite."""
from pathlib import Path
import importlib.util
import json
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('authority_wire', ROOT / 'conformance/wire.py')
assert spec is not None and spec.loader is not None
wire = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wire)


def verifies(public, signature, preimage):
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        (directory / 'public.der').write_bytes(bytes.fromhex('302a300506032b6570032100' + public))
        (directory / 'signature').write_bytes(bytes.fromhex(signature))
        (directory / 'preimage').write_bytes(preimage)
        return subprocess.run(['openssl', 'pkeyutl', '-verify', '-rawin', '-pubin', '-keyform', 'DER',
                               '-inkey', str(directory / 'public.der'), '-sigfile', str(directory / 'signature'),
                               '-in', str(directory / 'preimage')], capture_output=True).returncode == 0


class AuthorityControls(unittest.TestCase):
    def test_group_has_exact_complete_identity_set_without_borrowing_other_groups(self):
        coverage = json.loads((ROOT / 'crates/coglet-mock/router2-coverage.json').read_text())
        names = coverage['additional_implemented']['removed-method-and-version-refusal']
        expected = {p.stem for p in (ROOT / 'conformance/hub2').glob('*.json')
                    if p.stem.startswith(('authority-', 'refusal-', 'runtime-alias-', 'runtime-removed-'))}
        expected |= {'patch-coglet-signer', 'patch-foreign-signer', 'native-alias-pause-step-canonical-retry',
                     'manage-read-expired-scope', 'manage-read-stale-generation-scope',
                     'manage-read-revoked-grant', 'manage-read-revoked-delegation'}
        self.assertEqual(set(names), expected)
        self.assertEqual(len(names), 66)
        self.assertTrue(set(names).isdisjoint(coverage['supplemental_cases']))
        self.assertNotIn('removed-method-and-version-refusal', coverage['additional_pending'])
        self.assertEqual(coverage['additional_pending'], ['queued-revocation-and-crash-atomicity',
                         'saturated-stream-control-fairness', 'signed-patch-build-provenance-replay'])

    def test_install_signatures_are_valid_under_only_the_unauthorized_selected_key(self):
        target = 'ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1'
        for suffix in ('foreign-signer', 'router-signer', 'invalid-signature'):
            body = json.loads((ROOT / f'conformance/hub2/authority-delegation-{suffix}.json').read_text())
            request = body['steps'][0]['send']
            proof = request['params']['delegation']
            preimage = b'coglet/hub/0:delegation\n' + wire.encode(proof['statement'])
            self.assertEqual(proof['statement']['coglet'], request['target'])
            self.assertEqual(proof['statement']['generation'], 9)
            self.assertEqual(verifies(proof['signer'], proof['signature'], preimage), suffix != 'invalid-signature')
            self.assertFalse(verifies(target, proof['signature'], preimage))
            self.assertEqual(body['steps'][1]['match']['error.code'], 'invalid_argument')
            self.assertEqual(body['steps'][2]['send']['method'], 'manage.read')

    def test_patch_signers_use_exact_frozen_preimage_not_a_corrupted_signature(self):
        keys = {'patch-coglet-signer': 'ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1',
                'patch-foreign-signer': 'ca93ac1705187071d67b83c7ff0efe8108e8ec4530575d7726879333dbdabe7c'}
        router = '8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394'
        for name, signer in keys.items():
            body = json.loads((ROOT / f'conformance/hub2/{name}.json').read_text())
            requests = [s['send'] for s in body['steps'] if s.get('send', {}).get('method') == 'manage.patch']
            candidate_frames = []
            current = None
            for step in body['steps']:
                frame = step.get('send', {})
                if frame.get('method') == 'manage.patch':
                    current = frame['correlation_id']
                if frame.get('type') == 'chunk' and current == requests[1]['correlation_id']:
                    candidate_frames.append(bytes.fromhex(frame['hex']))
            candidate = wire.decode(b''.join(candidate_frames))
            signature = candidate.pop('signature')
            candidate.update(hub=router, coglet=requests[1]['target'])
            preimage = b'coglet/hub/0:manage.patch\n' + wire.encode(candidate)
            self.assertTrue(verifies(signer, signature, preimage))
            self.assertFalse(verifies(router, signature, preimage))
            self.assertEqual(body['steps'][-2]['send']['method'], 'hub.receipt')
            self.assertEqual(body['steps'][-1]['match']['result']['state'], 'applied')

    def test_lifetime_cases_expect_no_receiver_custody_or_private_changes(self):
        expected = json.loads((ROOT / 'crates/coglet-runtime/examples/support/router2-manage-expected.json').read_text())
        for name, state in expected['cases'].items():
            if not name.startswith('authority-'):
                continue
            self.assertEqual(state['files'], state['base_files'], name)
            self.assertEqual(state['operations'], {}, name)
            self.assertEqual(state['audit'], [], name)
            self.assertEqual(state['changes'], [], name)
            self.assertEqual(state['pending'], [], name)
