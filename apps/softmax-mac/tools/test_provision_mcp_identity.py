import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("provision_mcp_identity", Path(__file__).with_name("provision_mcp_identity.py"))
assert spec is not None and spec.loader is not None
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class MCPIdentityProvisioningTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="mcp-install-", dir=os.environ.get("TMPDIR"))
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.root.chmod(0o700)
        self.owner = "coglet:" + "a" * 64
        self.surface = "surface:" + "b" * 64
        self.put("runtime.json", {"setup": {"contract_profile": "surface-0.2", "manifest": {"id": self.owner}}})
        self.put("binding.json", {"surface": "surface:" + "c" * 64, "permitted_coglets": [self.owner]})
        self.put("router_binding.json", {"surface": "surface:" + "d" * 64, "permitted_coglets": [self.owner]})

    def put(self, name, value):
        p = self.root / name
        p.write_text(json.dumps(value))
        p.chmod(0o600)

    def test_installs_exact_operator_id_actual_coglet_and_private_sdk_history(self):
        binding = module.provision(self.root, self.surface)
        self.assertEqual(binding, {"surface": self.surface, "permitted_coglets": [self.owner]})
        self.assertEqual(json.loads((self.root / "mcp-binding.json").read_text()), binding)
        history = (self.root / "mcp-surface/ledger.cbor").read_bytes()
        self.assertGreater(len(history), 1)
        self.assertIn(self.surface.encode(), history)
        for name in ("mcp-binding.json", ".mcp-install-reserved", "mcp-surface/ledger.cbor"):
            self.assertEqual((self.root / name).stat().st_mode & 0o777, 0o600)
        self.assertEqual((self.root / "mcp-surface").stat().st_mode & 0o777, 0o700)
        self.assertNotIn("grants", binding)

    def test_reinstall_or_lost_history_refuses_without_reset(self):
        module.provision(self.root, self.surface)
        history = self.root / "mcp-surface/ledger.cbor"
        history.write_bytes(b"preserved-history")
        with self.assertRaises((ValueError, OSError)):
            module.provision(self.root, self.surface)
        self.assertEqual(history.read_bytes(), b"preserved-history")
        history.unlink()
        with self.assertRaises((ValueError, OSError)):
            module.provision(self.root, "surface:" + "e" * 64)
        self.assertFalse(history.exists())

    def test_placeholder_malformed_and_colliding_ids_refuse_before_reservation(self):
        for value in ("softmax.mcp", "surface:" + "B" * 64, "surface:" + "b" * 63,
                      "surface:" + "c" * 64, "surface:" + "d" * 64):
            with self.subTest(value=value), self.assertRaises(ValueError):
                module.provision(self.root, value)
        self.assertFalse((self.root / ".mcp-install-reserved").exists())

    def test_mismatched_or_multiple_installed_owners_refuse(self):
        for owners in ([self.owner, self.owner], ["softmax.local"], ["coglet:" + "f" * 64]):
            self.put("binding.json", {"surface": "surface:" + "c" * 64, "permitted_coglets": owners})
            with self.assertRaises(ValueError):
                module.provision(self.root, self.surface)
        self.assertFalse((self.root / "mcp-binding.json").exists())

    def test_colliding_speech_and_router_refuse_before_reservation(self):
        self.put("router_binding.json", {"surface": "surface:" + "c" * 64, "permitted_coglets": [self.owner]})
        with self.assertRaises(ValueError):
            module.provision(self.root, self.surface)
        for name in (".mcp-install-reserved", "mcp-binding.json", "mcp-surface"):
            self.assertFalse((self.root / name).exists())

    def test_unsafe_input_permissions_symlinks_and_hardlinks_refuse(self):
        file = self.root / "runtime.json"
        file.chmod(0o644)
        with self.assertRaises(ValueError):
            module.provision(self.root, self.surface)
        file.chmod(0o600)
        saved = self.root / "saved"
        file.rename(saved)
        file.symlink_to(saved)
        with self.assertRaises(OSError):
            module.provision(self.root, self.surface)
        file.unlink()
        os.link(saved, file)
        with self.assertRaises(ValueError):
            module.provision(self.root, self.surface)

    def test_preexisting_history_is_never_claimed_by_a_new_identity(self):
        (self.root / "mcp-surface").mkdir(mode=0o700)
        with self.assertRaises(ValueError):
            module.provision(self.root, self.surface)
        self.assertFalse((self.root / "mcp-binding.json").exists())

    def test_partial_failure_retains_reservation_and_refuses_retry(self):
        original = module._write_new
        def fail_history(directory, name, data):
            if name == "ledger.cbor":
                raise OSError("injected disk failure")
            return original(directory, name, data)
        with patch.object(module, "_write_new", fail_history), self.assertRaises(OSError):
            module.provision(self.root, self.surface)
        self.assertTrue((self.root / ".mcp-install-reserved").exists())
        self.assertTrue((self.root / "mcp-binding.json").exists())
        with self.assertRaises(ValueError):
            module.provision(self.root, self.surface)
        self.assertFalse((self.root / "mcp-surface/ledger.cbor").exists())

    def test_root_symlink_and_group_writable_root_refuse(self):
        alias = self.root / "alias"
        alias.symlink_to(self.root, target_is_directory=True)
        with self.assertRaises(OSError):
            module.provision(alias, self.surface)
        self.root.chmod(0o770)
        with self.assertRaises(ValueError):
            module.provision(self.root, self.surface)


if __name__ == "__main__":
    unittest.main()
