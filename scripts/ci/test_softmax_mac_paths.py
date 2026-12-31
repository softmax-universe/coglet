import os
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

from softmax_mac_paths import (
    FILES,
    RUNTIME_ONLY_FILES,
    UI_APP_FILES,
    UI_APP_PREFIXES,
    XCFRAMEWORK_FILES,
    needs_mac,
    needs_ui_app,
    needs_xcframework,
)

ROOT = pathlib.Path(__file__).resolve().parents[2]


class MacPathsTests(unittest.TestCase):
    def test_rust_implementation_only_skips_native_build(self):
        self.assertFalse(needs_mac([
            'crates/coglet-runtime/src/database.rs',
            'crates/coglet-runtime/src/native_engine.rs',
            'crates/coglet-proto/src/lib.rs',
            'crates/coglet-mock/src/lib.rs',
            'crates/coglet-engine-wamr/src/lib.rs',
            'sdk/surface-rust/src/lib.rs',
        ]))

    def test_app_swift_and_boundary_inputs_build(self):
        for path in sorted(FILES) + [
            'apps/softmax-mac/Sources/App.swift',
            'surfaces/face-mac/Sources/Face.swift',
            'sdk/surface-swift/Sources/Surface.swift',
            'crates/coglet-runtime/include/coglet_runtime.h',
            'coglets/speech-echo/src/lib.rs',
        ]:
            with self.subTest(path=path):
                self.assertTrue(needs_mac([path]))

    def test_installed_browser_sources_select_native_app_without_xcframework(self):
        for path in ("crates/coglet-hub/src/bin/browser_installed_host.rs",
                     "crates/coglet-hub/src/browser_process.rs",
                     "crates/coglet-hub/Cargo.toml",
                     "crates/coglet-runtime/src/browser_provider_native.rs"):
            with self.subTest(path=path):
                self.assertTrue(needs_mac([path]))
                self.assertTrue(needs_ui_app([path]))
                self.assertFalse(needs_xcframework([path]))

    def test_bundled_catalogs_select_native_app_without_xcframework(self):
        project = (ROOT / "apps/softmax-mac/project.yml").read_text()
        bundled = set(re.findall(r"spec/catalogs/[\w.]+", project))
        self.assertEqual(len(bundled), 11)
        for path in sorted(bundled):
            with self.subTest(path=path):
                self.assertTrue((ROOT / path).is_file())
                self.assertTrue(needs_mac([path]))
                self.assertTrue(needs_ui_app([path]))
                self.assertFalse(needs_xcframework([path]))

    def test_hub_non_build_inputs_skip_both_native_jobs(self):
        paths = [
            'crates/coglet-hub/tests/promotion/build_compiled.rs',
            'crates/coglet-hub/tests/build/compiled_qualification.rs',
            'crates/coglet-hub/tests/with space\nand newline.rs',
            'crates/coglet-hub/README.md',
            'crates/coglet-hub/docs/nested/architecture.md',
            'crates/coglet-hub/check_r3.py',
            'crates/coglet-hub/pre_check_r3_extra.py',
        ]
        for selector in (needs_mac, needs_ui_app):
            for path in paths:
                with self.subTest(selector=selector.__name__, path=path):
                    self.assertFalse(selector([path]))
            self.assertFalse(selector(paths))
            self.assertTrue(selector(paths + ['crates/coglet-hub/src/lib.rs']))
            for flags in ([], ['--ui-app']):
                result = subprocess.check_output(
                    [sys.executable, str(ROOT / 'scripts/ci/softmax_mac_paths.py'), *flags],
                    input=('\0'.join(paths) + '\0').encode(),
                )
                self.assertEqual(result, b'false\n')

    def test_production_hub_and_exclusion_lookalikes_keep_app_coverage(self):
        for path in (
            'crates/coglet-hub/src/lib.rs', 'crates/coglet-hub/src/main.rs',
            'crates/coglet-hub/src/work_service.rs', 'crates/coglet-hub/src/kernel.rs',
            'crates/coglet-hub/build.rs', 'crates/coglet-hub/Cargo.toml',
            'crates/coglet-hub/testsupport/data.rs', 'crates/coglet-hub/tests.rs',
            'crates/coglet-hub/check_r3.rs', 'crates/coglet-hub/check_r3.py.bak',
            'crates/coglet-hub/src/check_r3.py', 'crates/coglet-hub/README.md.rs',
        ):
            with self.subTest(path=path):
                self.assertTrue(needs_mac([path]))
                self.assertTrue(needs_ui_app([path]))
                self.assertFalse(needs_xcframework([path]))
        self.assertTrue(needs_mac(['apps/softmax-mac/README.md']))
        self.assertTrue(needs_ui_app(['apps/softmax-mac/README.md']))
        self.assertFalse(needs_mac(['crates/coglet-hub-fake/src/lib.rs']))

    def test_common_wire_dependencies_select_mac_without_broad_mock_prefix(self):
        self.assertTrue(needs_mac(['sdk/surface-python/coglet_surface/surface.py']))
        self.assertTrue(needs_mac(['crates/coglet-mock/examples/app_surface_peer.rs']))
        self.assertFalse(needs_mac(['sdk/surface-python-fake/x.py',
                                    'crates/coglet-mock/examples/other.rs',
                                    'crates/coglet-mock/examples/app_surface_peer.rs.bak']))

    def test_empty_docs_and_prefix_lookalikes_skip(self):
        self.assertFalse(needs_mac([]))
        self.assertFalse(needs_mac(['docs/design.md', 'apps/softmax-mac-fake/x',
                                    'crates/coglet-runtime/src/ffi.rs.bak']))

    def test_mixed_changes_and_unusual_names(self):
        self.assertTrue(needs_mac(['crates/coglet-proto/src/lib.rs',
                                  'apps/softmax-mac/with space\nand newline.swift']))

    def test_deep_main_includes_replaced_pending_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                return subprocess.check_output(['git', *args], cwd=tmp, text=True).strip()

            def commit(name):
                path = pathlib.Path(tmp) / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('fixture')
                git('add', '.')
                git('commit', '-qm', name)
                return git('rev-parse', 'HEAD')

            def selected(base):
                return subprocess.check_output(
                    [sys.executable, str(ROOT / 'scripts/ci/softmax_mac_paths.py'), '--deep-main'],
                    cwd=tmp, env=dict(os.environ, BASE_SHA=base, GITHUB_SHA=git('rev-parse', 'HEAD')),
                    text=True,
                ).strip()

            git('init', '-q')
            git('config', 'user.email', 'ci@example.invalid')
            git('config', 'user.name', 'CI fixture')
            green = commit('README.md')
            pending = commit('crates/coglet-runtime/src/database.rs')
            commit('surfaces/observability-ui/test/canvas.test.mjs')
            commit('docs/ideas/plan.md')
            self.assertEqual(selected(green), 'true')
            self.assertEqual(selected(pending), 'false')
            self.assertEqual(selected(''), 'true')
            commit('docs/adr/0003-determinism-rules.md')
            self.assertEqual(selected(pending), 'true')

    def test_real_git_rename_out_of_app_and_deleted_boundary_still_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                return subprocess.check_output(['git', '-C', tmp, *args])
            git('init', '-q')
            git('config', 'user.email', 'ci@example.invalid')
            git('config', 'user.name', 'CI fixture')
            path = pathlib.Path(tmp) / 'apps/softmax-mac/old.swift'
            path.parent.mkdir(parents=True)
            path.write_text('// fixture\n')
            git('add', '.'); git('commit', '-qm', 'base')
            path.rename(pathlib.Path(tmp) / 'moved.swift')
            git('add', '-A')
            names = git('diff', '--cached', '--name-only', '--no-renames', '-z')
            result = subprocess.check_output(
                [sys.executable, str(ROOT / 'scripts/ci/softmax_mac_paths.py')], input=names)
            self.assertEqual(result, b'true\n')

    def test_gate_shell_fails_closed_and_accepts_only_legitimate_skip(self):
        import os
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        gate = workflow.split('  softmax-mac-deep-gate:', 1)[1].split('  macos-swift-packages:', 1)[0]
        script = gate.split('        run: |\n', 1)[1].split('      - uses:', 1)[0]
        script = '\n'.join(line[10:] for line in script.splitlines())
        for paths, selected, ui_app, reuse, event, build, snapshots, expected in [
            ('success', 'true', 'true', 'false', 'pull_request', 'success', 'success', True),
            ('success', 'true', 'false', 'false', 'pull_request', 'success', 'skipped', True),
            ('success', 'false', 'false', 'false', 'pull_request', 'skipped', 'skipped', True),
            ('success', 'true', 'true', 'true', 'pull_request', 'skipped', 'skipped', True),
            ('success', 'true', 'false', 'true', 'pull_request', 'skipped', 'skipped', True),
            # Snapshots must succeed when ui_app=true and be skipped when ui_app=false or reused.
            ('success', 'true', 'true', 'false', 'pull_request', 'success', 'failure', False),
            ('success', 'true', 'true', 'false', 'pull_request', 'success', 'skipped', False),
            ('success', 'true', 'false', 'false', 'pull_request', 'success', 'failure', False),
            ('success', 'true', 'false', 'false', 'pull_request', 'success', 'success', False),
            ('success', 'true', '', 'false', 'pull_request', 'success', 'skipped', False),
            # Reuse is limited to explicit labels or full exact-commit dispatches.
            ('success', 'true', 'true', 'true', 'merge_group', 'skipped', 'skipped', False),
            ('success', 'true', 'true', 'true', 'schedule', 'skipped', 'skipped', False),
            ('success', 'true', 'true', 'true', 'workflow_dispatch', 'skipped', 'skipped', True),
            ('success', 'true', 'true', 'true', 'pull_request', 'failure', 'skipped', False),
            ('success', 'true', 'true', 'true', 'pull_request', 'skipped', 'failure', False),
            ('success', 'true', 'true', 'true', 'pull_request', 'success', 'skipped', False),
            ('success', 'false', 'false', 'true', 'pull_request', 'skipped', 'skipped', False),
            # Classic fail-closed cases.
            ('failure', '', 'true', 'false', 'pull_request', 'skipped', 'skipped', False),
            ('cancelled', 'false', 'false', 'false', 'pull_request', 'skipped', 'skipped', False),
            ('success', 'true', 'true', 'false', 'pull_request', 'failure', 'skipped', False),
            ('success', 'true', 'true', 'false', 'merge_group', 'skipped', 'skipped', False),
            ('success', '', 'false', 'false', 'pull_request', 'skipped', 'skipped', False),
            ('success', 'false', 'false', 'false', 'pull_request', 'success', 'skipped', False),
            ('success', 'true', 'true', 'bogus', 'merge_group', 'skipped', 'skipped', False),
        ]:
            with self.subTest(
                paths=paths, selected=selected, ui_app=ui_app, reuse=reuse,
                event=event, build=build, snapshots=snapshots,
            ):
                env = dict(
                    os.environ,
                    EVENT_NAME=event,
                    PATHS_RESULT=paths,
                    BUILD_SELECTED=selected,
                    UI_APP_SELECTED=ui_app,
                    REUSE_VERIFIED=reuse,
                    SWIFT_RESULT=build, RUNTIME_RESULT=build, APP_RESULT=build,
                    SNAPSHOTS_RESULT=snapshots, UI_TESTS_2_RESULT=snapshots,
                )
                result = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', script], env=env)
                self.assertEqual(result.returncode == 0, expected)

        for shard in ("SWIFT_RESULT", "RUNTIME_RESULT", "APP_RESULT", "SNAPSHOTS_RESULT", "UI_TESTS_2_RESULT"):
            for conclusion in ("failure", "skipped", "cancelled", ""):
                with self.subTest(shard=shard, conclusion=conclusion):
                    env = dict(os.environ, EVENT_NAME="pull_request", IS_DRAFT="false",
                               PATHS_RESULT="success", BUILD_SELECTED="true", UI_APP_SELECTED="true",
                               REUSE_VERIFIED="false", SWIFT_RESULT="success", RUNTIME_RESULT="success",
                               APP_RESULT="success", SNAPSHOTS_RESULT="success", UI_TESTS_2_RESULT="success")
                    env[shard] = conclusion
                    result = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', script], env=env)
                    self.assertNotEqual(result.returncode, 0)

    def test_workflow_runs_on_main_and_merge_group_without_path_filter(self):
        fast_wf = (ROOT / '.github/workflows/softmax-mac.yml').read_text()
        fast_triggers = fast_wf.split('permissions:', 1)[0]
        self.assertIn('  merge_group:', fast_triggers)
        self.assertIn('  pull_request:', fast_triggers)
        self.assertNotIn('paths:', fast_triggers)
        self.assertIn('branches: [main]', fast_triggers)
        self.assertNotIn('runs-on: macos', fast_wf)
        self.assertIn('softmax-mac-gate:', fast_wf)
        # All three former fast-workflow classes still run on main in deep.
        deep = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        self.assertIn('--filter SoftmaxAppSurfaceTests', deep)
        self.assertIn("--skip 'RuntimeHostTests|MCPAdapterTests|SoftmaxAppSurfaceTests'", deep)
        self.assertNotIn('RealtimeVoiceSessionTests', deep.split('--skip ', 1)[1].split('\n', 1)[0])
        self.assertNotIn('BabybearFaceTests', deep.split('--skip ', 1)[1].split('\n', 1)[0])

        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        triggers = workflow.split('permissions:', 1)[0]
        self.assertIn('  workflow_dispatch:', triggers)
        self.assertNotIn('  push:', triggers)
        self.assertIn("  schedule:\n    - cron: '41 */2 * * *'\n", triggers)
        self.assertIn('  pull_request:\n    types: [labeled]\n', triggers)
        self.assertNotIn('  merge_group:', triggers)
        self.assertNotIn('paths:', triggers)
        self.assertIn('actions: read', workflow)
        self.assertIn('build=true', workflow)
        self.assertIn('needs: changes', workflow)
        self.assertIn(
            "if: needs.changes.outputs.macos == 'true' && needs.changes.outputs.reuse_verified != 'true'",
            workflow,
        )
        self.assertIn('set -euo pipefail', workflow)

    def test_scheduled_selection_uses_verified_interval_and_keeps_manual_full(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        selection = workflow.split('          if [[ "$EVENT_NAME" == schedule ]]; then', 1)[1].split('          elif ', 1)[0]
        self.assertIn('softmax_mac_paths.py --main-selection', selection)
        self.assertNotIn('status=success', selection)
        for key in ('macos', 'ui_app', 'universal', 'xcframework'):
            self.assertIn(key + ')', selection)
        prefix = workflow.split('          if [[ "$EVENT_NAME" == schedule ]]; then', 1)[0]
        for flag in ('build', 'ui_app', 'universal', 'xcframework'):
            self.assertIn(flag + '=true', prefix)
        # Dispatch keeps full selection; reuse needs full exact-commit proof.
        dispatch = workflow.split('          if [[ "$EVENT_NAME" == workflow_dispatch ]]; then', 1)[1].split('          fi', 1)[0]
        self.assertIn('--require-ui-app true --require-xcframework --require-universal', dispatch)
        self.assertIn('--expected-sha "$(git rev-parse HEAD)"', dispatch)
        self.assertNotIn('build=false', dispatch)
        self.assertIn('softmax_mac_paths.py --ui-app', workflow)

    def test_xcframework_selector_matches_only_ffi_boundary_inputs(self):
        for path in sorted(XCFRAMEWORK_FILES) + [
            'crates/coglet-runtime/include/coglet_runtime.h',
        ]:
            with self.subTest(path=path):
                self.assertTrue(needs_xcframework([path]))
        self.assertFalse(needs_xcframework([
            'apps/softmax-mac/Sources/SoftmaxApp/App.swift',
            'surfaces/face-mac/Sources/Face.swift',
            'sdk/surface-swift/Sources/Surface.swift',
            '.github/workflows/softmax-mac.yml',
        ]))

    def test_ui_app_selector_skips_only_non_ffi_runtime_workspace_inputs(self):
        # Pure non-FFI Rust runtime/Cargo workspace files still run Softmax Mac
        # helper/socket tests (needs_mac=True) while skipping Xcode UI/app steps.
        for path in sorted(RUNTIME_ONLY_FILES):
            with self.subTest(runtime_only=path):
                self.assertTrue(needs_mac([path]))
                self.assertFalse(needs_ui_app([path]))
        # Every UI/App, FFI header, cbindgen, and CI workflow input selects ui_app=True.
        for path in sorted(UI_APP_FILES) + [
            'apps/softmax-mac/Sources/SoftmaxApp/App.swift',
            'surfaces/face-mac/Sources/Face.swift',
            'sdk/surface-swift/Sources/Surface.swift',
            'sdk/surface-python/coglet_surface/surface.py',
            'crates/coglet-runtime/include/coglet_runtime.h',
            'coglets/speech-echo/src/lib.rs',
        ]:
            with self.subTest(ui_app=path):
                self.assertTrue(needs_mac([path]))
                self.assertTrue(needs_ui_app([path]))
        self.assertTrue(needs_xcframework(['crates/coglet-runtime/Cargo.toml']))
        self.assertFalse(needs_ui_app(['crates/coglet-runtime/Cargo.toml']))
        self.assertEqual(UI_APP_FILES | RUNTIME_ONLY_FILES, FILES)
        self.assertFalse(UI_APP_FILES & RUNTIME_ONLY_FILES)
        # CLI --ui-app flag and fail-closed invalid flag handling.
        out_false = subprocess.check_output(
            [sys.executable, str(ROOT / 'scripts/ci/softmax_mac_paths.py'), '--ui-app'],
            input=(
                b'crates/coglet-runtime/src/surface.rs\0'
                b'crates/coglet-runtime/src/lib.rs\0'
                b'crates/coglet-runtime/Cargo.toml\0'
            ),
        )
        self.assertEqual(out_false, b'false\n')
        out_true = subprocess.check_output(
            [sys.executable, str(ROOT / 'scripts/ci/softmax_mac_paths.py'), '--ui-app'],
            input=b'crates/coglet-runtime/src/lib.rs\0crates/coglet-runtime/src/ffi.rs\0',
        )
        self.assertEqual(out_true, b'true\n')
        bad_flag = subprocess.run(
            [sys.executable, str(ROOT / 'scripts/ci/softmax_mac_paths.py'), '--unknown'],
            input=b'',
            capture_output=True,
        )
        self.assertEqual(bad_flag.returncode, 2)

    def test_native_jobs_install_targets_for_repo_pinned_toolchain(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        for name in ('macos-swift-packages', 'macos-runtime-conformance', 'macos-app-release'):
            job = re.split(r'\n  [a-z][\w-]*:', workflow.split(f'  {name}:\n', 1)[1], maxsplit=1)[0]
            with self.subTest(job=name):
                # An @stable installer adds targets to stable, not the toolchain
                # rust-toolchain.toml selects for Cargo/Xcode helper builds.
                self.assertNotIn('dtolnay/rust-toolchain@stable', job)
                self.assertIn('rustup target add ${{', job)
                self.assertIn("needs.changes.outputs.universal == 'true'", job)
                self.assertIn("needs.changes.outputs.xcframework == 'true'", job)
                self.assertIn("'wasm32-wasip1 aarch64-apple-darwin x86_64-apple-darwin'", job)
                self.assertIn("'wasm32-wasip1 aarch64-apple-darwin'", job)

    def test_hosted_ui_runs_independently_and_keeps_qualification(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        upstream, snapshots = workflow.split('  macos-snapshots:\n', 1)
        snapshots = snapshots.split('  macos-ui-tests-2:\n', 1)[0]
        self.assertIn('needs: [changes]\n', snapshots)
        self.assertNotIn('needs.macos.', snapshots)
        self.assertNotIn('actions/download-artifact', snapshots)
        self.assertNotIn('Softmax-ui-test-products-attempt-', upstream)
        self.assertNotIn('Softmax-ui-helpers-attempt-', upstream)
        self.assertIn('needs: [changes, macos-swift-packages, macos-runtime-conformance, macos-app-release, macos-snapshots, macos-ui-tests-2]', upstream)
        self.assertIn('xcodebuild build-for-testing', upstream)
        self.assertIn('-skip-testing:SoftmaxUITests', upstream)
        self.assertIn('xcodebuild test -project Softmax.xcodeproj -scheme Softmax', snapshots)
        self.assertEqual(snapshots.count('-only-testing:SoftmaxUITests'), 1)
        self.assertIn("COGLET_HELPER_HOST_ONLY: '1'", snapshots)
        self.assertIn("SOFTMAX_SHARED_CARGO_TARGET_DIR: '1'", snapshots)
        self.assertIn("COGLET_HELPER_DEV_DEBUG: '1'", snapshots)
        self.assertIn('uses: ./.github/actions/softmax-ui-setup', snapshots)
        setup = (ROOT / '.github/actions/softmax-ui-setup/action.yml').read_text()
        self.assertIn('dtolnay/rust-toolchain@stable', setup)
        self.assertIn('uses: ./.github/actions/rust-cache', setup)
        self.assertIn('cargo build --locked -p coglet-mock --example app_surface_peer', snapshots)
        self.assertIn('--example qualify_apple_guest', snapshots)
        self.assertIn('tools/install_speech_echo.py --output-dir "$RUNNER_TEMP/speech-echo"', snapshots)
        self.assertIn('--fixture "$RUNNER_TEMP/speech-echo"', snapshots)
        self.assertIn('test-runtime-termination.py', snapshots)
        self.assertIn('--design-snapshots', snapshots)
        self.assertIn('scripts/check-design-snapshots.py --actual build/DesignSnapshots', snapshots)

    def test_prebuilt_rust_binaries_are_keyed_on_every_non_swift_input(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        workflow += (ROOT / '.github/actions/softmax-ui-setup/action.yml').read_text()
        commands = set(re.findall(r'hash="\$\((git ls-files [^|]+)\|', workflow))
        # The app-release cache deliberately includes Swift and docs too.
        commands.discard('git ls-files -s -- . ')
        self.assertEqual(len(commands), 1)
        command = commands.pop()
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                return subprocess.run(['git', *args], cwd=tmp, check=True, capture_output=True)
            def inputs(path, text):
                file = pathlib.Path(tmp, path)
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(text)
                git('add', '-A')
                return subprocess.check_output(command, shell=True, cwd=tmp)
            git('init', '-q')
            base = inputs('crates/a/src/lib.rs', 'one')
            for path in ('apps/softmax-mac/Sources/App.swift', 'docs/note.md'):
                self.assertEqual(inputs(path, 'x'), base, path)
            for path in ('crates/a/src/lib.rs', 'Cargo.lock', 'rust-toolchain.toml', 'spec/catalogs/a.json',
                         'apps/softmax-mac/Surface/catalog.v1.json', 'apps/softmax-mac/scripts/build-helper.sh',
                         '.github/workflows/softmax-mac-deep.yml'):
                changed = inputs(path, 'two')
                self.assertNotEqual(changed, base, path)
                base = changed

    def test_prebuilt_rust_binaries_use_exact_keys_and_never_skip_a_step(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        setup = (ROOT / '.github/actions/softmax-ui-setup/action.yml').read_text()
        workflow = workflow.replace('      - uses: ./.github/actions/softmax-ui-setup\n', '\n'.join('  ' + line for line in setup.split('  steps:\n', 1)[1].splitlines()) + '\n')
        restores = workflow.split('      - name: Restore prebuilt Rust binaries\n')[1:]
        self.assertEqual(len(restores), 3)
        for restore in restores:
            step = restore.split('      - name:', 1)[0]
            self.assertNotIn('restore-keys', step)
            self.assertIn('steps.rust-inputs.outputs.hash', step)
            self.assertIn('steps.toolchain.outputs.swift_xcode_hash', step)
        # A file that survived another cache must not pass for an exact hit.
        for before, after in zip(workflow.split('      - name: Restore prebuilt Rust binaries\n'), restores):
            removed = before.rsplit('          rm -rf ', 1)[1].split('\n', 1)[0]
            paths = after.split('          path: |\n', 1)[1].split('          key: ', 1)[0].split('\n')
            for path in filter(None, (p.strip() for p in paths)):
                self.assertIn('"' + path.replace('${{ runner.temp }}', '$RUNNER_TEMP') + '"', removed)
        # Reuse is decided inside build steps only, never as a step condition.
        self.assertNotRegex(workflow, r'(?m)^        if: .*steps\.rust-bins\.outputs\.cache-hit')

    def test_cold_mac_deep_jobs_keep_grandfathered_timeouts(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        expected = {
            'macos-swift-packages': 20,
            'macos-runtime-conformance': 55,
            'macos-app-release': 75,
            'macos-snapshots': 75,
            'macos-ui-tests-2': 75,
        }
        for name, limit in expected.items():
            job = re.split(r'\n  [a-z][\w-]*:', workflow.split(f'  {name}:\n', 1)[1], maxsplit=1)[0]
            with self.subTest(job=name):
                timeout = re.search(r'^    timeout-minutes: (\d+)$', job, re.M)
                self.assertIsNotNone(timeout)
                self.assertEqual(int(timeout[1]), limit)

    def test_helper_and_mock_builds_share_one_cargo_invocation(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        for name in ('macos-swift-packages', 'macos-runtime-conformance'):
            with self.subTest(job=name):
                job = re.split(r'\n  [a-z][\w-]*:', workflow.split(f'  {name}:\n', 1)[1], maxsplit=1)[0]
                build = job.split('      - name: Build real hub helper and mock launcher\n', 1)[1].split('      - name:', 1)[0]
                self.assertEqual(build.count('cargo build --locked'), 1)
                self.assertIn('cargo build --locked -p softmax-hub-link -p coglet-mock --bin softmax-hub-link --example hub --example app_surface_peer', build)
                self.assertIn('cargo test --locked -p coglet-mock --example app_surface_peer', build)
                self.assertIn('set -euo pipefail', build)
                self.assertNotIn('if:', build)

    def test_hosted_mac_qualification_and_release_runner_boundaries(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        release_wf = (ROOT / '.github/workflows/softmax-mac-release.yml').read_text()
        macos_job = workflow.split('  macos-swift-packages:\n', 1)[1].split('  macos-snapshots:\n', 1)[0]
        snapshots_job = workflow.split('  macos-snapshots:\n', 1)[1].split('  macos-ui-tests-2:\n', 1)[0]
        self.assertIn('runs-on: macos-latest', macos_job)
        self.assertIn('runs-on: macos-latest', snapshots_job)
        self.assertIn('timeout-minutes: 75', snapshots_job)
        snapshots_timeout = int(
            next(
                line.split(':', 1)[1].strip()
                for line in snapshots_job.splitlines()
                if line.startswith('    timeout-minutes:')
            )
        )
        self.assertGreaterEqual(snapshots_timeout, 45)
        self.assertIn("&& needs.changes.outputs.ui_app == 'true'", snapshots_job)
        self.assertEqual(release_wf.count('runs-on: blacksmith-12vcpu-macos-27'), 2)
        self.assertNotIn('runs-on: macos-latest', release_wf)
        self.assertIn('ui_app=true', workflow)
        self.assertIn('softmax_mac_paths.py --ui-app', workflow)
        self.assertIn('--require-ui-app "$ui_app"', workflow)
        self.assertIn('--ui-app "$BUILT_UI_APP"', workflow)


    def test_hosted_ui_caches_derived_data_and_swiftpm_without_caching_evidence(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        self.assertNotIn('cache-hit', workflow.split('  macos-snapshots:\n', 1)[1])
        snapshots = (ROOT / '.github/actions/softmax-ui-setup/action.yml').read_text()
        snapshots = '\n'.join('  ' + line for line in snapshots.split('  steps:\n', 1)[1].splitlines())
        cache = snapshots.split('      - name: Cache hosted GUI DerivedData and SwiftPM\n', 1)[1].split('      - uses: dtolnay/', 1)[0]
        self.assertIn('apps/softmax-mac/build/Build', cache)
        self.assertIn('apps/softmax-mac/.build-arm64', cache)
        self.assertIn('steps.toolchain.outputs.swift_xcode_hash', cache)
        self.assertIn('github.sha', cache)
        self.assertIn('restore-keys:', cache)
        self.assertNotIn('TestResults', cache)
        self.assertNotIn('DesignSnapshots', cache)
        self.assertNotIn('DesignComparisons', cache)
        # Always execute native tests/rendering; a cache hit is never qualification.
        self.assertNotIn('cache-hit', snapshots)

    def test_pull_request_runs_restore_caches_without_saving(self):
        workflow = (ROOT / '.github/workflows/softmax-mac-deep.yml').read_text()
        guard = "github.event_name != 'pull_request'"
        # actions/cache saves in its post step, so only the split actions are allowed.
        self.assertNotIn('uses: actions/cache@', workflow)
        steps = re.split(r'(?m)^(?=      - |  [a-z][\w-]*:$)', workflow)
        counts = {}
        for action, required in (
            ('actions/cache/save@', f'if: {guard} && '),
            ('astral-sh/setup-uv@', 'save-cache: ${{ ' + guard + ' }}'),
            ('./.github/actions/rust-cache', 'save-if: ${{ ' + guard + ' }}'),
        ):
            matching = [step for step in steps if f'uses: {action}' in step]
            counts[action] = len(matching)
            for step in matching:
                with self.subTest(step=step):
                    if action == 'actions/cache/save@':
                        step = step.replace("needs.changes.outputs.xcframework == 'true' && ", '')
                    if action == 'astral-sh/setup-uv@' and "save-cache: 'false'" in step:
                        self.assertIn(step, workflow.split('  macos-ui-tests-2:\n', 1)[1])
                    else:
                        self.assertIn(required, step)
        self.assertEqual(counts['actions/cache/save@'], 12)
        self.assertEqual(workflow.count('uses: ./.github/actions/softmax-ui-setup'), 2)
        self.assertEqual(workflow.count('uses: actions/cache/restore@'), 9)
        setup = (ROOT / '.github/actions/softmax-ui-setup/action.yml').read_text()
        self.assertEqual(setup.count('uses: actions/cache/restore@'), 3)
        self.assertNotIn('uses: actions/cache/save@', setup)
        self.assertIn('save-if: ${{ inputs.save-cache }}', setup)
        second = workflow.split('  macos-ui-tests-2:\n', 1)[1]
        self.assertEqual(second.count("save-cache: 'false'"), 2)
        self.assertNotIn('actions/cache/save@', second)
        self.assertTrue(all(counts.values()), counts)
        shared = (ROOT / '.github/actions/rust-cache/action.yml').read_text()
        self.assertIn('save-if: ${{ inputs.save-if }}', shared)

    def test_ui_toolchain_fingerprint_is_bound_to_checkout_root(self):
        script = ROOT / 'apps/softmax-mac/scripts/ui-test-toolchain.sh'
        env_base = {
            'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@example.com',
            'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@example.com',
            'GIT_AUTHOR_DATE': '2000-01-01T00:00:00Z',
            'GIT_COMMITTER_DATE': '2000-01-01T00:00:00Z',
        }
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            stubs = tmp_path / 'bin'
            stubs.mkdir()
            for name in ('sw_vers', 'xcode-select', 'xcodebuild', 'swift', 'xcrun'):
                stub = stubs / name
                stub.write_text('#!/bin/sh\necho stub-%s\n' % name)
                stub.chmod(0o755)
            env = {**os.environ, **env_base, 'PATH': f'{stubs}:{os.environ["PATH"]}'}

            def make_repo(name):
                repo = tmp_path / name
                repo.mkdir()
                for cmd in (['init', '-q'], ['commit', '-q', '--allow-empty', '-m', 'x']):
                    subprocess.run(['git', *cmd], cwd=repo, env=env, check=True)
                return repo

            def fingerprint(repo):
                return subprocess.run(
                    ['bash', str(script)], cwd=repo, env=env, check=True,
                    capture_output=True, text=True,
                ).stdout.strip()

            first, second = make_repo('a'), make_repo('b')
            self.assertEqual(fingerprint(first), fingerprint(first))
            self.assertNotEqual(fingerprint(first), fingerprint(second))


if __name__ == '__main__':
    unittest.main()
