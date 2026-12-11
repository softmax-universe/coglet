"""Tests for Steel-Thread Part 2 Mac provisioning (`install_steel_thread.py`)."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

APP = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("install_steel_thread", APP / "tools/install_steel_thread.py")
assert SPEC is not None and SPEC.loader is not None
installer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(installer)


class SteelThreadProvisioningTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="steel-thread-prov-")
        self.addCleanup(self.temp.cleanup)
        self.tmp = Path(self.temp.name)
        self.fake_hub = self.tmp / "fake-coglet-hub.sh"
        self.fake_hub.write_text("#!/bin/sh\necho '{}'\n", encoding="utf-8")
        self.fake_hub.chmod(0o700)

    def test_creates_private_softmax_parent_under_normal_umask(self):
        runtime = self.tmp / "Application Support" / "Softmax" / "runtime"
        previous = os.umask(0o022)
        try:
            installer._prepare_runtime_directory(runtime)
        finally:
            os.umask(previous)
        self.assertEqual(runtime.parent.stat().st_mode & 0o7777, 0o700)
        self.assertEqual(runtime.stat().st_mode & 0o7777, 0o700)

    def test_refuses_existing_unsafe_softmax_parent_without_repair(self):
        parent = self.tmp / "Softmax"
        parent.mkdir()
        parent.chmod(0o755)
        with self.assertRaises(ValueError):
            installer._prepare_runtime_directory(parent / "runtime")
        self.assertEqual(parent.stat().st_mode & 0o7777, 0o755)
        self.assertFalse((parent / "runtime").exists())
        parent.rmdir()
        actual = self.tmp / "actual"
        actual.mkdir(mode=0o700)
        parent.symlink_to(actual, target_is_directory=True)
        with self.assertRaises(OSError):
            installer._prepare_runtime_directory(parent / "runtime")
        self.assertTrue(parent.is_symlink())
        self.assertFalse((actual / "runtime").exists())

    def test_rejects_bad_identities_and_existing_runtime_without_building(self):
        with self.assertRaises(ValueError):
            installer.install(
                output_dir=self.tmp / "out",
                wal=Path("relative.wal"),
                receiver_clock_offset=0,
                hosted_hub="a" * 64,
                hosted_addresses=["127.0.0.1:4433"],
                hosted_executor="coglet:" + "b" * 64,
                coglet_hub_bin=self.fake_hub,
            )
        with self.assertRaises(ValueError):
            installer.install(
                output_dir=self.tmp / "out2",
                wal=self.tmp / "out2/state.wal",
                receiver_clock_offset=0,
                hosted_hub="bad",
                hosted_addresses=["127.0.0.1:4433"],
                hosted_executor="coglet:" + "b" * 64,
                coglet_hub_bin=self.fake_hub,
            )

    def test_missing_or_invalid_receiver_mapping_refuses_before_any_side_effect(self):
        for offset in (None, True, 1.5, -(1 << 63) - 1, 1 << 63):
            with self.subTest(offset=offset), patch.object(installer, "_run_hub") as hub:
                with self.assertRaisesRegex(ValueError, "receiver.clock.offset"):
                    installer.install(
                        output_dir=self.tmp / "unmapped", wal=self.tmp / "unmapped/state.wal",
                        hosted_hub="a" * 64, hosted_addresses=["127.0.0.1:4433"],
                        hosted_executor="coglet:" + "b" * 64, coglet_hub_bin=self.fake_hub,
                        receiver_clock_offset=offset,
                    )
                hub.assert_not_called()
                self.assertFalse((self.tmp / "unmapped").exists())

    def test_install_writes_dual_bindings_catalogs_and_work_router(self):
        for offset in (0, -900_000, 8_000_000_000):
            with self.subTest(offset=offset):
                self._assert_install_writes_dual_bindings_catalogs_and_work_router(offset)

    def test_install_preserves_aliased_ancestor_in_work_router(self):
        alias = self.tmp / "alias"
        alias.symlink_to(self.tmp, target_is_directory=True)
        self.tmp = alias / "fixtures"
        self.tmp.mkdir(mode=0o700)
        self._assert_install_writes_dual_bindings_catalogs_and_work_router()

    def _assert_install_writes_dual_bindings_catalogs_and_work_router(self, offset=8_000_000_000):
        out = self.tmp / f"runtime-{offset}"
        wal = out / "state.wal"
        hosted_hub = "1" * 64
        hosted_exec = "coglet:" + "2" * 64
        local_hub = "3" * 64
        face_coglet = "coglet:" + "4" * 64

        pin_payloads = []

        def fake_run_hub(bin_path, args):
            cmd = args[0]
            if cmd == "identity":
                return {"hub": local_hub}
            if cmd == "coglet-identity":
                Path(args[1]).write_text("aa" * 32, encoding="utf-8")
                Path(args[1]).chmod(0o600)
                return {"coglet": face_coglet}
            if cmd == "pin-work":
                pin_payloads.append(json.loads(Path(args[2]).read_text(encoding="utf-8")))
                return {"hub": local_hub, "coglet": face_coglet, "device": "5" * 64}
            raise AssertionError(f"unexpected hub cmd: {args}")

        def fake_run(cmd, **kwargs):
            if cmd[0] == "cargo" and "rustc" in cmd:
                target_dir = Path(kwargs["env"]["CARGO_TARGET_DIR"])
                rel = target_dir / "wasm32-wasip1/release"
                rel.mkdir(parents=True, exist_ok=True)
                (rel / "coglet_face.wasm").write_bytes(b"\0asm\x01\0\0\0" + b"\0" * 16)
            return None

        with patch.object(installer, "_run_hub", side_effect=fake_run_hub), patch.object(
            installer.speech_echo, "run", side_effect=fake_run
        ):
            summary = installer.install(
                output_dir=out,
                wal=wal,
                hosted_hub=hosted_hub,
                hosted_addresses=["100.104.201.88:4433"],
                hosted_executor=hosted_exec,
                coglet_hub_bin=self.fake_hub,
                realtime_route="gemini_live",
                household="7" * 32,
                receiver_clock_offset=offset,
            )

        self.assertEqual(summary["face_coglet"], face_coglet)
        self.assertEqual(summary["local_hub"], local_hub)
        self.assertEqual(summary["receiver_clock_offset"], offset)
        self.assertEqual(len(pin_payloads), 1)
        self.assertEqual(pin_payloads[0]["role"], "Origin")
        self.assertEqual(pin_payloads[0]["attending"], f"hub:{hosted_hub}")
        self.assertFalse((out / "hub_state/pin_work.json").exists())

        binding = json.loads((out / "binding.json").read_text(encoding="utf-8"))
        router_binding = json.loads((out / "router_binding.json").read_text(encoding="utf-8"))
        self.assertNotEqual(binding["surface"], router_binding["surface"])
        self.assertEqual(binding["permitted_coglets"], [face_coglet])
        self.assertEqual(router_binding["permitted_coglets"], [face_coglet])

        runtime = json.loads((out / "runtime.json").read_text(encoding="utf-8"))
        self.assertEqual(runtime["setup"]["contract_profile"], "surface-0.2")
        self.assertEqual(len(runtime["trusted_extension_catalogs"]), 3)
        self.assertNotIn("trusted_extension_catalog", runtime)
        self.assertIn("/code/face/work.json", runtime["setup"]["initial_files"])
        self.assertEqual(
            bytes.fromhex(runtime["setup"]["initial_files"]["/code/face/realtime.json"]),
            b'{"route": "gemini_live"}',
        )

        work_router = json.loads((out / "work_router.json").read_text(encoding="utf-8"))
        self.assertEqual(work_router["peering"]["drive"]["peers"][f"hub:{hosted_hub}"]["receiver_clock_offset"], offset)
        # Preserve the lexical path: resolving it here contradicts the installer's
        # no-follow directory validation (and differs for macOS /var aliases).
        self.assertEqual(work_router["hub_state_dir"], os.path.abspath(out / "hub_state"))
        self.assertEqual(
            work_router["peering"]["drive"]["peers"][f"hub:{hosted_hub}"]["addresses"],
            ["100.104.201.88:4433"],
        )

        # Must refuse overwriting an existing install or dangling runtime symlink.
        with self.assertRaises(ValueError):
            installer.install(
                output_dir=out,
                wal=wal,
                receiver_clock_offset=0,
                hosted_hub=hosted_hub,
                hosted_addresses=["100.104.201.88:4433"],
                hosted_executor=hosted_exec,
                coglet_hub_bin=self.fake_hub,
            )

        symlink_out = self.tmp / f"symlink_runtime-{offset}"
        symlink_out.mkdir()
        (symlink_out / "runtime.json").symlink_to(self.tmp / "missing-target.json")
        with self.assertRaises(ValueError):
            installer.install(
                output_dir=symlink_out,
                receiver_clock_offset=0,
                wal=self.tmp / "wal_dir2" / "face.wal",
                hosted_hub=hosted_hub,
                hosted_addresses=["100.104.201.88:4433"],
                hosted_executor=hosted_exec,
                coglet_hub_bin=self.fake_hub,
            )


if __name__ == "__main__":
    unittest.main()
