import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
from release_deployment import DEPLOYMENTS, install_mcp_deployment


class ManagedDeploymentTests(unittest.TestCase):
    def test_exact_acceptance_release_copies_reviewed_bytes(self):
        source = SCRIPTS.parent/'deployments/adr0049-acceptance/mcp-deployment.v1.json'
        with tempfile.TemporaryDirectory() as d:
            receipt = install_mcp_deployment(Path(d), 'softmax-mac-v0.0.1-rc16')
            output = Path(d)/'Contents/Resources/mcp-deployment.v1.json'
            self.assertEqual(output.read_bytes(), source.read_bytes())
            self.assertEqual(receipt, {'profile': 'adr0049-acceptance',
                                      'sha256': hashlib.sha256(source.read_bytes()).hexdigest()})

    def test_diagnostic_acceptance_rc18_copies_same_sealed_authority(self):
        source = SCRIPTS.parent/'deployments/adr0049-acceptance/mcp-deployment.v1.json'
        with tempfile.TemporaryDirectory() as d:
            receipt = install_mcp_deployment(Path(d), 'softmax-mac-v0.0.1-rc18')
            self.assertEqual((Path(d)/'Contents/Resources/mcp-deployment.v1.json').read_bytes(), source.read_bytes())
            self.assertEqual(receipt, {'profile': 'adr0049-acceptance',
                'sha256': hashlib.sha256(source.read_bytes()).hexdigest()})

    def test_unconfigured_releases_and_proof_stay_unconfigured(self):
        for tag in ['softmax-mac-v0.0.1-rc1', 'softmax-mac-v0.0.1-rc15',
                    'softmax-mac-v0.0.1-rc19', 'softmax-mac-v0.0.1', 'softmax-mac-v1.0.0']:
            with self.subTest(tag=tag), tempfile.TemporaryDirectory() as d:
                self.assertIsNone(install_mcp_deployment(Path(d), tag))
                self.assertFalse((Path(d)/'Contents/Resources/mcp-deployment.v1.json').exists())

    def test_no_silent_deployment_in_reused_archive(self):
        with tempfile.TemporaryDirectory() as d:
            receipt = install_mcp_deployment(Path(d), 'softmax-mac-v0.0.1-rc17')
            self.assertIsNotNone(receipt)
            self.assertEqual(receipt, {'profile': 'adr0049-acceptance',
                'sha256': hashlib.sha256((SCRIPTS.parent/'deployments/adr0049-acceptance/mcp-deployment.v1.json').read_bytes()).hexdigest()})
        for tag in ['softmax-mac-v0.0.1-rc16', 'softmax-mac-v1.0.0']:
            with self.subTest(tag=tag), tempfile.TemporaryDirectory() as d:
                resource = Path(d)/'Contents/Resources/mcp-deployment.v1.json'
                resource.parent.mkdir(parents=True)
                resource.write_bytes(b'prior deployment')
                with self.assertRaises(ValueError): install_mcp_deployment(Path(d), tag)
                self.assertEqual(resource.read_bytes(), b'prior deployment')
                resource.unlink()
                resource.symlink_to(Path(d)/'missing')
                with self.assertRaises(ValueError): install_mcp_deployment(Path(d), tag)

    def test_mapping_cannot_enable_stable_release(self):
        with tempfile.TemporaryDirectory() as d, patch.dict(DEPLOYMENTS, {'softmax-mac-v1.0.0': 'adr0049-acceptance'}):
            with self.assertRaises(ValueError): install_mcp_deployment(Path(d), 'softmax-mac-v1.0.0')

    def test_source_required_regular_and_bounded(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d)/'deployments'
            app = Path(d)/'Softmax.app'
            profile = base/'adr0049-acceptance'
            profile.mkdir(parents=True)
            source = profile/'mcp-deployment.v1.json'
            for content in [None, b'', b'x'*65_537]:
                if content is not None: source.write_bytes(content)
                with self.assertRaises(ValueError): install_mcp_deployment(app, 'softmax-mac-v0.0.1-rc16', base)
            source.unlink()
            target = Path(d)/'other'; target.write_bytes(b'{}'); source.symlink_to(target)
            with self.assertRaises(ValueError): install_mcp_deployment(app, 'softmax-mac-v0.0.1-rc16', base)


if __name__ == '__main__':
    unittest.main()
