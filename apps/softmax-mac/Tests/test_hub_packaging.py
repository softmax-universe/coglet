"""Portable helper build orchestration tests, not native binary proof."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = [str(Path(__file__).resolve().parents[1] / "scripts/build-helper.sh"), "hub"]
RUNTIME_SCRIPT = [str(Path(__file__).resolve().parents[1] / "scripts/build-helper.sh"), "runtime"]
WORK_HUB_SCRIPT = [str(Path(__file__).resolve().parents[1] / "scripts/build-helper.sh"), "work-hub"]


class HubPackagingTests(unittest.TestCase):
    def test_unknown_or_missing_selector_refuses_without_touching_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            destination = Path(directory) / "existing helper"
            destination.write_bytes(b"original")
            entry = SCRIPT[0]
            for args in ([], ["unknown", str(destination)], ["runtime"], ["runtime", ""],
                         ["runtime", str(destination), "extra"]):
                with self.subTest(args=args):
                    result = subprocess.run(["bash", entry, *args], capture_output=True)
                    self.assertEqual(result.returncode, 64)
                    self.assertEqual(destination.read_bytes(), b"original")

    def test_workflow_helper_scripts_exist(self):
        import re
        repo = Path(__file__).resolve().parents[3]
        for workflow in (repo / ".github/workflows").glob("*.yml"):
            for path in re.findall(r"apps/softmax-mac/scripts/build-[a-z-]+\.sh", workflow.read_text()):
                with self.subTest(workflow=workflow.name, script=path):
                    self.assertTrue((repo / path).is_file())

    def _make_fake_tools(self, root: Path, host_triple: str = 'aarch64-apple-darwin') -> Path:
        tools = root / 'bin'
        tools.mkdir()
        for name, body in {
            'cargo': '''#!/bin/bash
set -eu
printf 'cargo %s\\n' "$*" >> "$BUILD_LOG"
targets=()
profile_dir='release'
bin_name='softmax-hub-link'
while [[ $# -gt 0 ]]; do
  if [[ "$1" == '--target' ]]; then targets+=("$2"); shift; fi
  if [[ "$1" == '--profile' && "${2:-}" == 'dev' ]]; then profile_dir='debug'; shift; fi
  if [[ "$1" == '--bin' ]]; then bin_name="$2"; shift; fi
  shift
done
for target in "${targets[@]}"; do
mkdir -p "$CARGO_TARGET_DIR/$target/$profile_dir"
if [[ "$bin_name" == 'softmax-runtime' ]]; then
  cat > "$CARGO_TARGET_DIR/$target/$profile_dir/$bin_name" <<'EOF'
#!/bin/bash
if [[ "${1:-}" == '--features' ]]; then
  printf 'engine=wamr host=%s\n' "$0"
fi
EOF
  chmod 755 "$CARGO_TARGET_DIR/$target/$profile_dir/$bin_name"
else
  printf '%s' "$target:$profile_dir" > "$CARGO_TARGET_DIR/$target/$profile_dir/$bin_name"
fi
done
''',
            'rustc': f'''#!/bin/bash
set -eu
printf 'rustc 1.100.0\\nhost: {host_triple}\\n'
''',
            'lipo': '''#!/bin/bash
set -eu
printf 'lipo %s\\n' "$*" >> "$BUILD_LOG"
if [[ "$1" == '-create' ]]; then
  while [[ "$1" != '-output' ]]; do shift; done
  cat > "$2" <<'EOF'
#!/bin/bash
if [[ "${1:-}" == '--features' ]]; then
  printf 'engine=wamr universal\n'
fi
EOF
  chmod 755 "$2"
else
  # Apple lipo requires one architecture per -verify_arch invocation.
  [[ $# == 3 && -f "$1" && "$2" == '-verify_arch' && ( "$3" == 'arm64' || "$3" == 'x86_64' ) ]] || exit 64
fi
''',
        }.items():
            path = tools / name
            path.write_text(body)
            path.chmod(0o755)
        return tools

    def test_builds_both_architectures_and_installs_verified_universal_helper(self):
        with tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR')) as tmp:
            root = Path(tmp)
            tools = self._make_fake_tools(root)
            destination = root / 'App With Spaces.app/Contents/Helpers/softmax-hub-link'
            env = dict(os.environ, PATH=str(tools) + ':' + os.environ['PATH'],
                       CARGO_TARGET_DIR=str(root / 'target'), BUILD_LOG=str(root / 'build.log'))
            env.pop('SOFTMAX_HUB_HELPER_HOST_ONLY', None)
            env.pop('COGLET_HELPER_HOST_ONLY', None)
            env.pop('COGLET_HELPER_DEV_DEBUG', None)
            env.pop('SOFTMAX_CI_PREBUILT_HELPER_DIR', None)
            result = subprocess.run(['bash', *SCRIPT, str(destination)], env=env,
                                    text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(destination.is_file())
            self.assertTrue(os.access(destination, os.X_OK))
            log = (root / 'build.log').read_text().splitlines()
            cargo = [line for line in log if line.startswith('cargo ')]
            self.assertEqual(len(cargo), 1)
            manifest = Path(__file__).resolve().parents[3] / 'Cargo.toml'
            self.assertTrue(all(f'--manifest-path {manifest} -p softmax-hub-link' in line for line in cargo))
            for target in ('aarch64-apple-darwin', 'x86_64-apple-darwin'):
                self.assertTrue(any('--target ' + target in line for line in cargo))
            self.assertTrue(all('--locked' in line and '--release' in line for line in cargo))
            self.assertTrue(any(' -verify_arch arm64' in line for line in log))
            self.assertTrue(any(' -verify_arch x86_64' in line for line in log))

    def test_host_only_builds_only_host_architecture(self):
        for flag in ('SOFTMAX_HUB_HELPER_HOST_ONLY', 'COGLET_HELPER_HOST_ONLY'):
            with self.subTest(flag=flag), tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR')) as tmp:
                root = Path(tmp)
                tools = self._make_fake_tools(root, host_triple='aarch64-apple-darwin')
                destination = root / 'App.app/Contents/Helpers/softmax-hub-link'
                env = dict(os.environ, PATH=str(tools) + ':' + os.environ['PATH'],
                           CARGO_TARGET_DIR=str(root / 'target'), BUILD_LOG=str(root / 'build.log'))
                env.pop('SOFTMAX_HUB_HELPER_HOST_ONLY', None)
                env.pop('COGLET_HELPER_HOST_ONLY', None)
                env.pop('COGLET_HELPER_DEV_DEBUG', None)
                env.pop('SOFTMAX_CI_PREBUILT_HELPER_DIR', None)
                env[flag] = '1'
                result = subprocess.run(['bash', *SCRIPT, str(destination)], env=env,
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(destination.is_file())
                self.assertTrue(os.access(destination, os.X_OK))
                log = (root / 'build.log').read_text().splitlines()
                cargo = [line for line in log if line.startswith('cargo ')]
                self.assertEqual(len(cargo), 1)
                self.assertIn('--target aarch64-apple-darwin', cargo[0])
                self.assertIn('--release', cargo[0])
                self.assertFalse(any('x86_64' in line for line in log))

    def test_dev_debug_profile_applies_only_when_host_only_enabled(self):
        for script, helper_name in (
            (SCRIPT, 'softmax-hub-link'),
            (RUNTIME_SCRIPT, 'cogletd'),
            (WORK_HUB_SCRIPT, 'coglet-hub'),
        ):
            with self.subTest(helper=helper_name, mode='host_only_debug'), tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR')) as tmp:
                root = Path(tmp)
                tools = self._make_fake_tools(root, host_triple='aarch64-apple-darwin')
                destination = root / 'App.app/Contents/Helpers' / helper_name
                env = dict(os.environ, PATH=str(tools) + ':' + os.environ['PATH'],
                           CARGO_TARGET_DIR=str(root / 'target'), BUILD_LOG=str(root / 'build.log'),
                           COGLET_HELPER_HOST_ONLY='1', COGLET_HELPER_DEV_DEBUG='1')
                env.pop('SOFTMAX_HUB_HELPER_HOST_ONLY', None)
                env.pop('SOFTMAX_CI_PREBUILT_HELPER_DIR', None)
                result = subprocess.run(['bash', *script, str(destination)], env=env,
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(destination.is_file())
                cargo = [line for line in (root / 'build.log').read_text().splitlines() if line.startswith('cargo ')]
                self.assertEqual(len(cargo), 1)
                self.assertIn('--profile dev', cargo[0])
                self.assertNotIn('--release', cargo[0])
                self.assertIn('--target aarch64-apple-darwin', cargo[0])
                if script == RUNTIME_SCRIPT:
                    self.assertIn('--bin softmax-runtime', cargo[0])
                    self.assertIn('--features native-engine', cargo[0])
            with self.subTest(helper=helper_name, mode='universal_ignores_dev_debug'), tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR')) as tmp:
                root = Path(tmp)
                tools = self._make_fake_tools(root, host_triple='aarch64-apple-darwin')
                destination = root / 'App.app/Contents/Helpers' / helper_name
                env = dict(os.environ, PATH=str(tools) + ':' + os.environ['PATH'],
                           CARGO_TARGET_DIR=str(root / 'target'), BUILD_LOG=str(root / 'build.log'),
                           COGLET_HELPER_DEV_DEBUG='1')
                env.pop('SOFTMAX_HUB_HELPER_HOST_ONLY', None)
                env.pop('COGLET_HELPER_HOST_ONLY', None)
                env.pop('SOFTMAX_CI_PREBUILT_HELPER_DIR', None)
                result = subprocess.run(['bash', *script, str(destination)], env=env,
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                cargo = [line for line in (root / 'build.log').read_text().splitlines() if line.startswith('cargo ')]
                self.assertEqual(len(cargo), 1)
                self.assertTrue(all('--release' in line and '--profile dev' not in line for line in cargo))
                if script == RUNTIME_SCRIPT:
                    self.assertTrue(all('--bin softmax-runtime' in line for line in cargo))

    def test_ci_prebuilt_helper_dir_used_only_under_host_only_and_fails_closed(self):
        with tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR')) as tmp:
            root = Path(tmp)
            tools = self._make_fake_tools(root, host_triple='aarch64-apple-darwin')
            prebuilt = root / 'prebuilt'
            prebuilt.mkdir()
            runtime_bin = prebuilt / 'softmax-runtime'
            runtime_bin.write_text('#!/bin/bash\nif [[ "${1:-}" == "--features" ]]; then printf "engine=wamr prebuilt\\n"; fi\n')
            runtime_bin.chmod(0o755)
            destination = root / 'App.app/Contents/Helpers/cogletd'
            build_log = root / 'build.log'
            build_log.write_text('')

            # 1. HOST_ONLY=1 installs verified prebuilt helper with zero cargo invocations.
            env = dict(
                os.environ,
                PATH=str(tools) + ':' + os.environ['PATH'],
                CARGO_TARGET_DIR=str(root / 'target'),
                BUILD_LOG=str(build_log),
                COGLET_HELPER_HOST_ONLY='1',
                SOFTMAX_CI_PREBUILT_HELPER_DIR=str(prebuilt),
            )
            res = subprocess.run(['bash', *RUNTIME_SCRIPT, str(destination)], env=env, text=True, capture_output=True)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertTrue(destination.is_file())
            self.assertFalse(any(l.startswith('cargo ') for l in build_log.read_text().splitlines()))

            # 2. Missing prebuilt binary fails closed.
            missing_dest = root / 'App.app/Contents/Helpers/coglet-hub'
            res_missing = subprocess.run(['bash', *WORK_HUB_SCRIPT, str(missing_dest)], env=env, text=True, capture_output=True)
            self.assertNotEqual(res_missing.returncode, 0)

            # 3. Universal/release mode ignores SOFTMAX_CI_PREBUILT_HELPER_DIR completely.
            build_log.write_text('')
            env.pop('COGLET_HELPER_HOST_ONLY', None)
            env.pop('SOFTMAX_HUB_HELPER_HOST_ONLY', None)
            res_univ = subprocess.run(['bash', *RUNTIME_SCRIPT, str(destination)], env=env, text=True, capture_output=True)
            self.assertEqual(res_univ.returncode, 0, res_univ.stderr)
            cargo = [l for l in build_log.read_text().splitlines() if l.startswith('cargo ')]
            self.assertEqual(len(cargo), 1)


if __name__ == '__main__':
    unittest.main()
