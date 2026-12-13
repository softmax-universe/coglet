"""Fail-closed parallel qualification contracts; hosted timings remain CI evidence."""
import importlib.util
from pathlib import Path
import re
import subprocess

import unittest

ROOT = Path(__file__).resolve().parents[2]


def jobs():
    return dict(re.findall(r"^  ([\w-]+):\n((?:^ {4}.*\n|^\n)*)",
                           (ROOT / '.github/workflows/rust.yml').read_text().split('\njobs:\n', 1)[1], re.M))


class ParallelQualification(unittest.TestCase):
    def test_current_source_has_no_legacy_generation_waivers(self):
        workflow = (ROOT / '.github/workflows/rust.yml').read_text()
        self.assertNotIn('rust_source.py', workflow)
        self.assertNotIn('-boundary', workflow)
        self.assertNotRegex(workflow, r'outputs\.[\w-]+-required')
        source = jobs()['source']
        self.assertIn('SELECTED_SHA: ${{ github.event.pull_request.head.sha || github.sha }}', source)
        self.assertIn('echo "scope=exact-head"', source)
        self.assertIn('python3 scripts/ci/ci_paths.py rust', source)
        self.assertIn('PR_DRAFT', source)
        self.assertIn('fetch-depth: 0', source)  # still needed for three-dot path diffs
        for name in ('rust_source.py', 'test_rust_source.py'):
            self.assertFalse((ROOT / 'scripts/ci' / name).exists())

    def test_exact_source_and_independent_runner_dag(self):
        workflow = jobs()
        self.assertEqual(set(workflow), {'source', 'transform-native', 'transform-publication', 'transform-runtime-arm', 'r3-aggregate', 'factory', 'memory', 'rust-core', 'rust-runtime', 'rust-e2e', 'rust'})
        self.assertIn('    needs: [source]\n', workflow['factory'])
        self.assertIn('    needs: [source]\n', workflow['memory'])
        self.assertIn('    needs: [source]\n', workflow['rust-core'])
        self.assertIn('    needs: [source]\n', workflow['rust-runtime'])
        self.assertIn('    needs: [source]\n', workflow['rust-e2e'])
        self.assertIn('    needs: [source, transform-native, transform-publication, transform-runtime-arm]\n', workflow['r3-aggregate'])
        for name in ('factory', 'memory', 'r3-aggregate', 'rust-core', 'rust-runtime', 'rust-e2e'):
            job = workflow[name]
            self.assertIn('    runs-on: blacksmith-16vcpu-ubuntu-2404\n', job)
            self.assertEqual(job.count('uses: actions/checkout@v4'), 1)
            self.assertIn('ref: ${{ needs.source.outputs.sha }}', job)
            self.assertNotIn('continue-on-error', job)
        aggregate = workflow['rust']
        self.assertIn('    needs: [source, transform-native, transform-publication, transform-runtime-arm, r3-aggregate, rust-core, rust-runtime, rust-e2e, factory, memory]\n', aggregate)
        self.assertIn('    if: always()\n', aggregate)
        self.assertNotIn('actions/checkout', aggregate)

    def test_required_aggregate_executes_and_rejects_every_non_success(self):
        aggregate = jobs()['rust']
        shell = aggregate.split('        run: |\n', 1)[1].split('\n      - ', 1)[0]
        dependencies = ('source', 'transform-native', 'transform-publication', 'transform-runtime-arm', 'r3-aggregate', 'rust-core', 'rust-runtime', 'rust-e2e', 'factory', 'memory')
        legs = ('transform-native', 'transform-publication', 'transform-runtime-arm', 'r3-aggregate', 'rust-core', 'rust-runtime', 'rust-e2e', 'factory', 'memory')
        def run(values, run_rust='true', reuse_verified='false', event='pull_request', bundle_mode='normal', workflow='rust'):
            script = (
                shell.replace('${{ needs.source.outputs.run-rust }}', run_rust)
                .replace('${{ needs.source.outputs.reuse-verified }}', reuse_verified)
                .replace('${{ github.event_name }}', event)
                .replace("${{ inputs.bundle-mode || 'normal' }}", bundle_mode)
                .replace('${{ github.workflow }}', workflow)
            )
            for dep in dependencies:
                token = '${{ needs.' + dep + '.result }}'
                self.assertGreaterEqual(script.count(token), 1)
                script = script.replace(token, values.get(dep, 'success'))
            self.assertNotIn('${{', script)
            return subprocess.run(['bash', '-e', '-c', script], capture_output=True).returncode
        # Selected Rust run: every leg must succeed, no skipped/failed/cancelled leg allowed.
        self.assertEqual(run({}, 'true'), 0)
        for dep in dependencies:
            for result in ('failure', 'cancelled', 'skipped', ''):
                with self.subTest(run_rust='true', dependency=dep, result=result):
                    self.assertNotEqual(run({dep: result}, 'true'), 0)
        # Non-Rust path skip: source must succeed and every leg must be skipped.
        skipped_legs = {leg: 'skipped' for leg in legs}
        self.assertEqual(run(skipped_legs, 'false'), 0)
        self.assertNotEqual(run({**skipped_legs, 'source': 'failure'}, 'false'), 0)
        for leg in legs:
            for result in ('failure', 'cancelled', 'success', ''):
                with self.subTest(run_rust='false', leg=leg, result=result):
                    self.assertNotEqual(run({**skipped_legs, leg: result}, 'false'), 0)
        # Verified merge_group reuse: permitted ONLY on merge_group + normal + direct rust workflow.
        self.assertEqual(run(skipped_legs, 'true', reuse_verified='true', event='merge_group', bundle_mode='normal', workflow='rust'), 0)
        for bad_event in ('pull_request', 'push', 'workflow_dispatch'):
            self.assertNotEqual(run(skipped_legs, 'true', reuse_verified='true', event=bad_event), 0)
        for bad_mode in ('prepare', 'proof'):
            self.assertNotEqual(run(skipped_legs, 'true', reuse_verified='true', event='merge_group', bundle_mode=bad_mode), 0)
        self.assertNotEqual(run(skipped_legs, 'true', reuse_verified='true', event='merge_group', bundle_mode='normal', workflow='dependency-mirror'), 0)
        self.assertNotEqual(run(skipped_legs, 'false', reuse_verified='true', event='merge_group'), 0)
        self.assertNotEqual(run({}, 'true', reuse_verified='true', event='merge_group'), 0)
        # Missing or invalid run-rust / reuse-verified output always fails closed.
        for bad in ('', 'TRUE', 'unknown'):
            with self.subTest(run_rust=bad):
                self.assertNotEqual(run({}, bad), 0)
                self.assertNotEqual(run(skipped_legs, bad), 0)
        for bad_reuse in ('TRUE', 'bogus'):
            with self.subTest(reuse=bad_reuse):
                self.assertNotEqual(run(skipped_legs, 'true', reuse_verified=bad_reuse, event='merge_group'), 0)

    def test_dependency_hygiene_is_required_before_compilation(self):
        workflow = jobs()
        self.assertNotIn('cargo-machete', workflow['source'])
        self.assertNotIn('cargo machete', workflow['source'])
        core = workflow['rust-core']
        self.assertIn('ref: ${{ needs.source.outputs.sha }}', core)
        cache = core.split('      - uses: actions/cache@v4', 1)[1].split('      - run: cargo fmt', 1)[0]
        self.assertIn('path: ~/.cargo/bin/cargo-machete', cache)
        self.assertIn('key: cargo-machete-0.9.1-${{ runner.os }}-${{ runner.arch }}', cache)
        self.assertIn('cargo install cargo-machete --version 0.9.1 --locked', cache)
        self.assertIn("steps.machete-cache.outputs.cache-hit != 'true'", cache)
        # Every audit/cache/install step is excluded from prepare/proof; no
        # registry access is introduced into the offline mirror qualification.
        self.assertEqual(cache.count("if: (inputs.bundle-mode || 'normal') == 'normal'"), 3)
        self.assertIn('run: cargo machete', cache)
        self.assertNotIn('continue-on-error', cache)
        self.assertLess(core.index('run: cargo machete'), core.index('cargo clippy'))
        self.assertIn('cargo clippy --workspace --all-targets --locked -- -D warnings', core)

    def test_standalone_cargo_paths_select_rust_but_docs_skip(self):
        spec = importlib.util.spec_from_file_location('hygiene_paths', ROOT / 'scripts/ci/ci_paths.py')
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        for prefix in ('apps/softmax-mac/example/', 'surfaces/example/', 'sdk/surface-go/example/', 'docs/example/'):
            for name in ('Cargo.toml', 'Cargo.lock'):
                with self.subTest(path=prefix + name):
                    self.assertTrue(module.needs_suite('rust', [prefix + name]))
        self.assertFalse(module.needs_suite('rust', ['docs/example.md']))
        for path in (
            'apps/softmax-mac/HubTransport/src/lib.rs',
            'apps/softmax-mac/Surface/runtime-probe/src/main.rs',
            'surfaces/example/src/lib.rs',
        ):
            with self.subTest(path=path):
                self.assertTrue(module.needs_suite('rust', [path]))

    def test_factory_entrypoint_once_and_core_coverage_retained(self):
        workflow = jobs()
        all_jobs = ''.join(workflow.values())
        self.assertEqual(all_jobs.count('run: bash coglets/factory/check.sh'), 1)
        self.assertIn('run: bash coglets/factory/check.sh', workflow['factory'])
        self.assertNotIn('coglets/factory/check.sh', workflow['rust-core'])
        self.assertEqual(all_jobs.count('python3 coglets/memory/check.py --out'), 1)
        self.assertIn('python3 coglets/memory/check.py --out', workflow['memory'])
        self.assertNotIn('coglets/memory/check.py', workflow['rust-core'])
        self.assertIn('check.py --aggregate-test', workflow['r3-aggregate'])
        self.assertIn('scripts/ci/cargo-test --locked -p coglet-transform', workflow['r3-aggregate'])
        self.assertIn('check_r3.py --aggregate', workflow['r3-aggregate'])
        core = workflow['rust-core']
        runtime = workflow['rust-runtime']
        e2e = workflow['rust-e2e']
        # Pin all pre-split execution steps, including multiline commands and
        # artifacts across the parallel rust-core, rust-runtime, and rust-e2e legs.
        for command in (
            'cargo fmt --all -- --check',
            'cargo clippy --workspace --all-targets --locked -- -D warnings',
            'cargo build --workspace --locked',
            'scripts/ci/cargo-test --workspace --exclude coglet-transform --locked',
        ):
            with self.subTest(job='rust-core', command=command):
                self.assertIn(command, core)
        for command in (
            'python3 scripts/ci/check_private_foundation.py',
            'scripts/ci/cargo-test --locked -p coglet-runtime --features native-engine --test device_lifecycle',
            'scripts/ci/cargo-test --locked -p coglet-engine-wamr --no-default-features --features aot',
            'cargo test --locked -p coglet-runtime --test sim_duplex_heard -- --ignored',
        ):
            with self.subTest(job='rust-runtime', command=command):
                self.assertIn(command, runtime)
                self.assertNotIn(command, core)
        for command in (
            'cargo build -p coglet-guest-rust --target wasm32-wasip1 --locked',
            'bash sdk/guest-rust/build-guests.sh',
            'python3 sdk/guest-rust/tests/test_wasm.py -v',
            'python3 sdk/guest-rust/tests/build_reference_cases.py --check',
            'for engine in mock wamr; do',
            'python3 sdk/guest-rust/tests/check_reports.py',
            'name: reference-coglets-wasm-',
            'bash tests/m1/run.sh', 'bash sim/check-native.sh',
            'bash tools/visualizer/check-native.sh', 'name: visualizer-native-proof-',
            'python crates/coglet-runtime/tools/test_profile_fixture_bridge.py',
            'python -m unittest discover -s conformance/tests -p test_expect_close.py -v',
            'python conformance/run --registry conformance/impls-surface02-runtime.toml',
            'name: runtime-surface02-',
            'cargo run --quiet -p coglet-runtime --bin cogletd',
        ):
            with self.subTest(job='rust-e2e', command=command):
                self.assertIn(command, e2e)

    def test_shared_union_closure_and_single_capture_preserve_bundle_modes(self):
        workflow = jobs()
        for name in ('rust-core', 'rust-runtime', 'rust-e2e', 'factory', 'memory'):
            job = workflow[name]
            self.assertEqual(job.count('uses: ./.github/actions/dependency-restore'), 1)
            self.assertIn('job: rust\n', job)
            self.assertNotIn('job: factory', job)
            self.assertIn("mode: ${{ inputs.bundle-mode || 'normal' }}", job)
            self.assertIn("release: ${{ inputs.bundle-release || 'auto' }}", job)
            if name not in ('memory', 'rust-core'):
                self.assertIn("enable-cache: ${{ inputs.bundle-mode != 'proof' }}", job)
        self.assertNotIn('dependency-capture', workflow['factory'])
        self.assertNotIn('dependency-capture', workflow['memory'])
        self.assertNotIn('dependency-capture', workflow['rust-runtime'])
        self.assertNotIn('dependency-capture', workflow['rust-e2e'])
        core = workflow['rust-core']
        self.assertEqual(core.count('uses: ./.github/actions/dependency-capture'), 1)
        fetch = "if: inputs.bundle-mode == 'prepare'\n        run: cargo fetch --locked --manifest-path coglets/factory/Cargo.toml"
        self.assertIn(fetch, core)
        self.assertLess(core.index(fetch), core.index('uses: ./.github/actions/dependency-capture'))
        self.assertIn("uses: ./.github/actions/dependency-capture\n        if: inputs.bundle-mode == 'prepare'\n        with:\n          job: rust", core)
        capture = (ROOT / '.github/actions/dependency-capture/action.yml').read_text()
        self.assertIn('name: dependency-${{ inputs.job }}', capture)
        restore = (ROOT / '.github/actions/dependency-restore/action.yml').read_text()
        self.assertIn('required=(--required)', restore)
        self.assertIn("if: inputs.mode == 'proof'", restore)
        self.assertIn('scripts/ci/deny_registries.py', restore)
        mirror = (ROOT / '.github/workflows/dependency-mirror.yml').read_text()
        self.assertIn('needs: [transport, prepare-rust, prepare-conformance]', mirror)
        self.assertNotIn('continue-on-error', mirror)

    def test_memory_locks_are_fetched_on_the_capture_runner(self):
        core = jobs()['rust-core']
        marker = 'name: Complete Memory Cargo closure for all four workspaces'
        self.assertLess(core.index(marker), core.index('uses: ./.github/actions/dependency-capture'))
        step = core.split(marker, 1)[1]
        step = step.split('      - uses: ./.github/actions/dependency-capture', 1)[0]
        self.assertIn("if: inputs.bundle-mode == 'prepare'", step)
        for manifest in (
            'coglets/memory/Cargo.toml',
            'coglets/memory/host/Cargo.toml',
            'coglets/memory/runner/Cargo.toml',
            'hosted-memory/Cargo.toml',
        ):
            self.assertTrue((ROOT / manifest).with_name('Cargo.lock').is_file())
            self.assertIn(f'cargo fetch --locked --manifest-path {manifest}', step)

    def test_shared_rust_bundle_restoration_is_fail_closed(self):
        spec = importlib.util.spec_from_file_location('bundle_parallel', ROOT / 'scripts/ci/dependency_bundle.py')
        assert spec is not None and spec.loader is not None
        bundle = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(bundle)
        def missing(name, directory):
            raise FileNotFoundError('fixture unavailable')
        self.assertFalse(bundle.restore_one('rust-cargo-fixture', {}, missing))
        with self.assertRaisesRegex(RuntimeError, 'required dependency bundle'):
            bundle.restore_one('rust-cargo-fixture', {}, missing, required=True)


if __name__ == '__main__':
    unittest.main()
