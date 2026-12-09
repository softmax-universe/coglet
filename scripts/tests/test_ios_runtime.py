"""Source admission regressions; native archive/link execution is a separate CI gate."""
from pathlib import Path
import os
import plistlib
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class IOSRuntimeAdmissionTests(unittest.TestCase):
    def test_arm64_simulator_has_explicit_target_and_simulator_sdk(self):
        source = (ROOT / 'crates/coglet-engine-wamr/build.rs').read_text()
        self.assertIn('"aarch64-apple-ios-sim"', source)
        self.assertIn('"iphonesimulator"', source)
    def test_builder_plan_has_separate_device_and_simulator_slices(self):
        builder = ROOT / 'scripts/build-ios-runtime-xcframework.sh'
        self.assertTrue(builder.is_file(), 'iOS framework producer is missing')
        result = subprocess.run(['bash', str(builder), '--plan'], text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            'aarch64-apple-ios iphoneos arm64',
            'aarch64-apple-ios-sim iphonesimulator arm64',
        ])

    def test_symbol_inventory_uses_the_rust_llvm_reader(self):
        source = (ROOT / 'scripts/build-ios-runtime-xcframework.sh').read_text()
        self.assertIn('llvm-tools-preview', source)
        self.assertIn('llvm-nm', source)
        self.assertNotIn('xcrun nm', source)

    def test_instance_api_is_sdk_linked_and_test_hook_is_rejected(self):
        source = (ROOT / 'scripts/build-ios-runtime-xcframework.sh').read_text()
        for name in ('create', 'start', 'status', 'stop', 'destroy'):
            self.assertIn('coglet_runtime_instance_' + name + '(', source)
        self.assertIn('coglet_surface_open_instance(', source)
        self.assertIn(' _coglet_runtime(_instance)?_test_panic$', source)

    def test_sdk_link_probe_includes_core_foundation_before_public_header(self):
        source = (ROOT / 'scripts/build-ios-runtime-xcframework.sh').read_text()
        self.assertIn('#include <CoreFoundation/CoreFoundation.h>\\n#include "coglet_runtime.h"', source)

    def test_inline_c_language_does_not_apply_to_static_archive(self):
        source = (ROOT / 'scripts/build-ios-runtime-xcframework.sh').read_text()
        self.assertIn('-x c - -x none', source)

    def test_distribution_refuses_fault_injection_request_before_writing(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'must-not-exist'
            env = dict(os.environ, COGLET_RUNTIME_TEST_HOOKS='1', COGLET_IOS_XCFRAMEWORK_OUTPUT=str(output))
            result = subprocess.run(['bash', str(ROOT / 'scripts/build-ios-runtime-xcframework.sh')],
                                    env=env, text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('fault-injection hooks', result.stderr)
            self.assertFalse(output.exists())


    def test_ios_wamr_build_fails_closed_on_exec_memory_without_map_jit(self):
        source = (ROOT / 'crates/coglet-engine-wamr/build.rs').read_text()
        self.assertIn('pinned os_mmap exec protection', source)
        self.assertIn('pinned os_mprotect exec protection', source)
        self.assertIn('if (prot & MMAP_PROT_EXEC)\\n        return NULL;', source)
        self.assertIn('if (prot & MMAP_PROT_EXEC)\\n        return -1;', source)

    def test_privacy_manifest_declares_required_reason_apis(self):
        manifest_path = ROOT / 'crates/coglet-runtime/ios/PrivacyInfo.xcprivacy'
        self.assertTrue(manifest_path.is_file(), 'iOS privacy manifest is missing')
        manifest = plistlib.loads(manifest_path.read_bytes())
        self.assertIs(manifest['NSPrivacyTracking'], False)
        self.assertEqual(manifest['NSPrivacyTrackingDomains'], [])
        self.assertEqual(manifest['NSPrivacyCollectedDataTypes'], [])
        apis = {
            entry['NSPrivacyAccessedAPICategory']: entry['NSPrivacyAccessedAPITypeReasons']
            for entry in manifest['NSPrivacyAccessedAPITypes']
        }
        self.assertEqual(
            apis,
            {
                'NSPrivacyAccessedAPICategorySystemBootTime': ['35F9.1'],
                'NSPrivacyAccessedAPICategoryFileTimestamp': ['C617.1'],
            },
        )


if __name__ == '__main__':
    unittest.main()
