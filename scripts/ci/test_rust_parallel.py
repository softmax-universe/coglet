"""Fail-closed parallel qualification contracts; hosted timings remain CI evidence."""
import importlib.util
from pathlib import Path
import re
import subprocess

import unittest

ROOT = Path(__file__).resolve().parents[2]


def jobs():
    return dict(re.findall(r"^  ([\w-]+):\n((?:^ {4}.*\n|^\n)*)",
                           (ROOT / '.github/workflows/rust-deep.yml').read_text().split('\njobs:\n', 1)[1], re.M))


class ParallelQualification(unittest.TestCase):
    def test_current_source_has_no_legacy_generation_waivers(self):
        workflow = (ROOT / '.github/workflows/rust-deep.yml').read_text()
        self.assertNotIn('rust_source.py', workflow)
        self.assertNotIn('-boundary', workflow)
        self.assertNotRegex(workflow, r'outputs\.(?!recall-required)[\w-]+-required')
        source = jobs()['source']
        self.assertIn('SELECTED_SHA: ${{ github.event.pull_request.head.sha || github.sha }}', source)
        self.assertIn('echo "scope=exact-head"', source)
        self.assertIn('python3 scripts/ci/ci_paths.py rust', source)
        self.assertIn('PR_DRAFT', source)
        self.assertIn('fetch-depth: 0', source)  # still needed for three-dot path diffs
        for name in ('rust_source.py', 'test_rust_source.py'):
            self.assertFalse((ROOT / 'scripts/ci' / name).exists())

    def test_source_checkout_uses_selected_manifest_version(self):
        # A PR may predate a qualification-file relocation on main. Its source
        # validator, classifier and tree hash must come from the qualified head,
        # not the synthetic merge tree; merge_group still qualifies github.sha.
        source = jobs()['source']
        checkout = source.split('      - uses: actions/checkout@v4', 1)[1].split('      - name:', 1)[0]
        self.assertIn('ref: ${{ github.event.pull_request.head.sha || github.sha }}', checkout)
        self.assertIn('fetch-depth: 0', checkout)
        self.assertEqual(source.count('uses: actions/checkout@v4'), 1)

    def test_daily_stability_schedule_qualifies_main(self):
        stability = (ROOT / '.github/workflows/stability.yml').read_text()
        self.assertIn("  schedule:\n    - cron: '23 3 * * *'\n", stability)
        self.assertIn(
            "  rust-deep:\n"
            "    if: ${{ github.event_name == 'schedule' && github.ref == 'refs/heads/main' }}\n"
            "    permissions:\n"
            "      contents: read\n"
            "      actions: read\n"
            "    uses: ./.github/workflows/rust-deep.yml\n", stability)

    def test_exact_source_and_independent_runner_dag(self):
        workflow = jobs()
        self.assertEqual(set(workflow), {'source', 'transform-native', 'transform-publication', 'transform-runtime-x86', 'transform-runtime-arm', 'r3-aggregate', 'factory', 'memory', 'rust-core', 'rust-runtime', 'rust-e2e', 'rust-visualizer', 'apple-check-per-crate', 'rust-deep'})
        self.assertIn('    needs: [source]\n', workflow['factory'])
        self.assertIn('    needs: [source]\n', workflow['memory'])
        self.assertIn('    needs: [source]\n', workflow['rust-core'])
        self.assertIn('    needs: [source]\n', workflow['rust-runtime'])
        self.assertIn('    needs: [source]\n', workflow['rust-e2e'])
        self.assertIn('    needs: [source, transform-native, transform-publication, transform-runtime-x86, transform-runtime-arm]\n', workflow['r3-aggregate'])
        for name in ('factory', 'memory', 'r3-aggregate', 'rust-core', 'rust-runtime', 'rust-e2e', 'rust-visualizer', 'apple-check-per-crate'):
            job = workflow[name]
            self.assertIn('    runs-on: blacksmith-8vcpu-ubuntu-2404\n', job)
            self.assertEqual(job.count('uses: actions/checkout@v4'), 1)
            self.assertIn('ref: ${{ needs.source.outputs.sha }}', job)
            self.assertNotIn('continue-on-error', job)
        self.assertIn('    needs: [source]\n', workflow['rust-visualizer'])
        aggregate = workflow['rust-deep']
        self.assertIn('    needs: [source, transform-native, transform-publication, transform-runtime-x86, transform-runtime-arm, r3-aggregate, rust-core, rust-runtime, rust-e2e, rust-visualizer, factory, memory, apple-check-per-crate]\n', aggregate)
        self.assertIn("    if: always() && (github.event_name != 'pull_request' || github.event.label.name == 'full-ci')\n", aggregate)
        # Gate job stays cheap: only a scripts/ci sparse checkout to invoke the
        # shared attestation writer (no full tree, no cargo).
        self.assertEqual(aggregate.count('uses: actions/checkout@v4'), 1)
        self.assertIn('sparse-checkout: scripts/ci', aggregate)
        self.assertIn('python3 scripts/ci/ci_tree_hash.py write-attestation', aggregate)

    def test_required_aggregate_executes_and_rejects_every_non_success(self):
        aggregate = jobs()['rust-deep']
        shell = aggregate.split('        run: |\n', 1)[1].split('\n      - ', 1)[0]
        dependencies = ('source', 'transform-native', 'transform-publication', 'transform-runtime-x86', 'transform-runtime-arm', 'r3-aggregate', 'rust-core', 'rust-runtime', 'rust-e2e', 'rust-visualizer', 'factory', 'memory')
        legs = ('transform-native', 'transform-publication', 'transform-runtime-x86', 'transform-runtime-arm', 'r3-aggregate', 'rust-core', 'rust-runtime', 'rust-e2e', 'rust-visualizer', 'factory', 'memory')
        def run(values, run_rust='true', reuse_verified='false', event='pull_request', workflow='rust', recall='true'):
            script = (
                shell.replace('${{ needs.source.outputs.run-rust }}', run_rust)
                .replace('${{ needs.source.outputs.reuse-verified }}', reuse_verified)
                .replace('${{ needs.source.outputs.recall-required }}', recall)
                .replace('${{ github.event_name }}', event)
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
        self.assertEqual(run({}, recall='false'), 0)
        for recall in ('', 'bogus', 'TRUE'):
            self.assertNotEqual(run({}, recall=recall), 0)
        for event in ('merge_group', 'push', 'workflow_call', 'schedule'):
            self.assertNotEqual(run({}, event=event, recall='false'), 0)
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
        # Verified merge_group reuse: permitted ONLY on merge_group + direct rust workflow.
        self.assertEqual(run(skipped_legs, 'true', reuse_verified='true', event='merge_group', workflow='rust'), 0)
        for bad_event in ('pull_request', 'push', 'workflow_dispatch'):
            self.assertNotEqual(run(skipped_legs, 'true', reuse_verified='true', event=bad_event), 0)
        self.assertNotEqual(run(skipped_legs, 'true', reuse_verified='true', event='merge_group', workflow='stability'), 0)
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
        # A cache miss can still find a binary from the runner image or the
        # Rust cache's cargo/bin restore. Reinstall the pinned version safely.
        self.assertIn('cargo install cargo-machete --version 0.9.1 --locked --force', cache)
        self.assertIn("steps.machete-cache.outputs.cache-hit != 'true'", cache)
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
            'scripts/ci/cargo-test --workspace --exclude coglet-transform --exclude coglet-factory --exclude coglet-memory-runner --locked',
        ):
            with self.subTest(job='rust-core', command=command):
                self.assertIn(command, core)
        for command in (
            'python3 scripts/ci/check_private_foundation.py',
            'scripts/ci/cargo-test --test device --locked -p coglet-runtime --features native-engine',
            'scripts/ci/cargo-test --locked -p coglet-engine-wamr --no-default-features --features aot',
            'cargo test --test native --locked -p coglet-runtime  -- sim_duplex_heard:: --ignored',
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
            'python crates/coglet-runtime/tools/test_profile_fixture_bridge.py',
            'python -m unittest discover -s conformance/tests -p test_expect_close.py -v',
            'python conformance/run --registry conformance/impls-surface02-runtime.toml',
            'name: runtime-surface02-',
            'cargo run --quiet -p coglet-runtime --bin cogletd',
        ):
            with self.subTest(job='rust-e2e', command=command):
                self.assertIn(command, e2e)

        self.assertIn('bash tools/visualizer/check-native.sh', workflow['rust-visualizer'])
        self.assertIn('name: visualizer-native-proof-', workflow['rust-visualizer'])
        self.assertNotIn('visualizer/check-native.sh', e2e)

    def test_standalone_crates_run_once_in_the_memory_leg(self):
        workflow = jobs()
        all_jobs = ''.join(workflow.values())
        for command in (
            'cargo test --locked --manifest-path tools/arc-eval/Cargo.toml',
            'cargo test --locked --manifest-path coglets/browser-work/Cargo.toml',
            'cargo test --locked --manifest-path surfaces/browser-runtime/core/Cargo.toml',
            'cargo test --locked --manifest-path coglets/standing-rules/Cargo.toml --test native',
            'bash coglets/standing-rules/tests/replay.sh',
            'bash coglets/skills/check.sh',
        ):
            with self.subTest(command=command):
                self.assertEqual(all_jobs.count(command), 1)
                self.assertIn(command, workflow['memory'])

    def test_core_builds_production_transform_tools_before_workspace_tests(self):
        core = jobs()['rust-core']
        build = 'cargo build --locked -p coglet-transform --bins'
        self.assertIn(build, core)
        self.assertLess(core.index(build), core.index('scripts/ci/cargo-test --workspace'))
        self.assertNotIn('--features test-fixtures', core)

    def test_linux_setup_uses_separate_cache_keys(self):
        workflow = jobs()
        keys = set()
        for name in ('rust-core', 'rust-runtime', 'rust-e2e', 'rust-visualizer', 'factory', 'memory', 'r3-aggregate'):
            job = workflow[name]
            self.assertEqual(job.count('uses: ./.github/actions/rust-cache'), 1)
            key = job.split('uses: ./.github/actions/rust-cache', 1)[1].split('key: ', 1)[1].splitlines()[0]
            self.assertNotIn(key, keys)
            keys.add(key)

    def test_r3_runtimes_depend_only_on_source_and_publication(self):
        workflow = jobs()
        producer = workflow['transform-publication']
        self.assertIn('check_r3.py --publication', producer)
        self.assertNotIn('check_r3.py --runtime', producer)
        for job in ('transform-runtime-x86', 'transform-runtime-arm'):
            self.assertIn('needs: [source, transform-publication]', workflow[job])
            self.assertIn('check_r3.py --runtime', workflow[job])


if __name__ == '__main__':
    unittest.main()
