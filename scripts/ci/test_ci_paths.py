#!/usr/bin/env python3
"""Unit tests for the fail-closed CI path classifier."""
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("ci_paths", ROOT / "scripts/ci/ci_paths.py")
assert SPEC is not None and SPEC.loader is not None
ci_paths = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ci_paths)


class PathClassificationTests(unittest.TestCase):
    def test_recorded_tool_deferral_runs_swift_command_gate(self):
        for name in ("Package.swift", "Sources/CogletDeferral/main.swift",
                     "Tests/CogletDeferralTests/CommandTests.swift", "Fixtures/recording.json"):
            with self.subTest(name=name):
                self.assertTrue(ci_paths.needs_suite("swift-codegen", ["tools/tool-deferral-swift/" + name]))
        self.assertFalse(ci_paths.needs_suite("swift-codegen", ["tools/unrelated/main.py"]))

    def test_docs_only_skips_all_code_suites(self):
        docs = ["docs/design/ios-app-store-plan.md", "README.md", "AGENTS.md", "crates/coglet-runtime/README.md"]
        for suite in ci_paths.SUITES:
            with self.subTest(suite=suite):
                self.assertFalse(ci_paths.needs_suite(suite, docs))

    def test_repopt_and_gitattributes_skip_code_suites_unless_mixed_with_code(self):
        repopt_and_gitattributes = [
            ".repopt/repo-loop.yaml",
            ".repopt/pop-quiz.jsonl",
            ".gitattributes",
        ]
        for suite in ci_paths.SUITES:
            with self.subTest(suite=suite, case="combined"):
                self.assertFalse(ci_paths.needs_suite(suite, repopt_and_gitattributes))
            for path in repopt_and_gitattributes:
                with self.subTest(suite=suite, path=path):
                    self.assertFalse(ci_paths.needs_suite(suite, [path]))
        mixed = [".repopt/repo-loop.yaml", "crates/coglet-types/src/lib.rs"]
        self.assertTrue(ci_paths.needs_suite("rust", mixed))

    def test_spec_or_conformance_markdown_fails_closed(self):
        for path in ("spec/abi.md", "conformance/README.md"):
            for suite in (s for s in ci_paths.SUITES if s != "flightdeck"):
                with self.subTest(suite=suite, path=path):
                    self.assertTrue(ci_paths.needs_suite(suite, [path]))

    def test_softmax_mac_skips_non_mac_suites_and_pure_ui_skips_conformance(self):
        ui_paths = ["apps/softmax-mac/Sources/App.swift", "apps/softmax-mac/Tests/AppTests.swift"]
        for suite in ("rust", "apple-check", "go", "python", "swift-codegen", "conformance"):
            with self.subTest(suite=suite):
                self.assertFalse(ci_paths.needs_suite(suite, ui_paths))
        # The app's conformance inputs remain fail-closed.
        for path in (
            "apps/softmax-mac/Surface/catalog.v1.json",
            "spec/catalogs/browser.catalog.v1.json",
            "apps/softmax-mac/tools/runtime-config.schema.json",
            "apps/softmax-mac/scripts/tests/test_browser_work_provisioning.py",
        ):
            with self.subTest(conformance_input=path):
                self.assertTrue(ci_paths.needs_suite("conformance", [path]))

    def test_aide_adapter_runs_the_suites_that_test_it(self):
        for suite in ("rust", "python"):
            with self.subTest(suite=suite):
                self.assertTrue(ci_paths.needs_suite(suite, ["surfaces/aide/coglet_aide/surface.py"]))
                self.assertFalse(ci_paths.needs_suite(suite, ["surfaces/face-mac/Sources/Face.swift"]))

    def test_standalone_crate_inputs_select_rust(self):
        for path in (
            "coglets/skills/manifest.json",
            "coglets/skills/check.sh",
            "coglets/standing-rules/installed.example.json",
            "coglets/standing-rules/tests/replay.sh",
            "coglets/browser-work/src/lib.rs",
            "surfaces/browser-runtime/core/src/page.catalog.json",
            "tools/arc-eval/fixtures/kit.json",
        ):
            with self.subTest(path=path):
                self.assertTrue(ci_paths.needs_suite("rust", [path]))
        self.assertFalse(ci_paths.needs_suite("rust", ["surfaces/browser-runtime/web/index.html"]))

    def test_standalone_rust_sources_cannot_skip_recursive_dependency_audit(self):
        for prefix in (
            "apps/softmax-mac/HubTransport/",
            "apps/softmax-mac/Surface/runtime-probe/",
            "surfaces/example/",
            "sdk/surface-go/example/",
            "docs/example/",
            ".repopt/example/",
        ):
            for name in ("Cargo.toml", "Cargo.lock", "src/lib.rs", "build.rs"):
                path = prefix + name
                with self.subTest(path=path):
                    self.assertTrue(ci_paths.needs_suite("rust", [path]))
                    self.assertTrue(ci_paths.needs_suite("rust", ["README.md", path]))
        self.assertFalse(ci_paths.needs_suite("rust", ["apps/softmax-mac/Sources/App.swift"]))

    def test_skills_skip_all_unrelated_suites_unless_mixed_with_code(self):
        skill_paths = ["skills/browser/runner.mjs", "skills/mindustry/tests/runner.test.mjs"]
        for suite in ci_paths.SUITES:
            with self.subTest(suite=suite, case="combined"):
                self.assertFalse(ci_paths.needs_suite(suite, skill_paths))
            for path in skill_paths:
                with self.subTest(suite=suite, path=path):
                    self.assertFalse(ci_paths.needs_suite(suite, [path]))

        mixed = ["skills/browser/runner.mjs", "crates/coglet-runtime/src/lib.rs"]
        self.assertTrue(ci_paths.needs_suite("rust", mixed))

        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            git = lambda *args: subprocess.run(
                ["git", "-C", str(repo), *args], check=True, text=True, capture_output=True
            ).stdout.strip()
            git("init", "-b", "main")
            git("config", "user.email", "test@example.com")
            git("config", "user.name", "Test")
            (repo / "README.md").write_text("base\n")
            git("add", ".")
            git("commit", "-m", "base")
            base = git("rev-parse", "HEAD")

            for rel in skill_paths:
                full = repo / rel
                full.parent.mkdir(parents=True, exist_ok=True)
                full.write_text("export default {};\n")
            git("add", ".")
            git("commit", "-m", "add skills")
            head = git("rev-parse", "HEAD")

            for event in ("pull_request", "merge_group"):
                for suite in ci_paths.SUITES:
                    with self.subTest(event=event, suite=suite):
                        self.assertFalse(ci_paths.should_run(suite, event, repo, base, head))

    def test_rust_source_keeps_native_and_conformance_checks(self):
        paths = ["crates/coglet-engine-wamr/build.rs"]
        for suite in ("rust", "apple-check", "conformance"):
            with self.subTest(suite=suite):
                self.assertTrue(ci_paths.needs_suite(suite, paths))
        for suite in ("go", "swift-codegen", "python"):
            with self.subTest(suite=suite):
                self.assertFalse(ci_paths.needs_suite(suite, paths))

        for extra in ("sim/tests/test_sim.py", "sdk/surface-python/client.py", "crates/data.json"):
            self.assertTrue(ci_paths.needs_suite("python", paths + [extra]))

    def test_console_only_edits_use_docs_checks(self):
        paths = ["tools/console/server.py", "tools/console/tests/model.test.mjs"]
        self.assertTrue(ci_paths.needs_console_tests(paths))
        for suite in ("rust", "python", "conformance"):
            self.assertFalse(ci_paths.needs_suite(suite, paths), suite)
            self.assertTrue(ci_paths.needs_suite(suite, paths + ["spec/wire.cddl"]), suite)
        self.assertTrue(ci_paths.needs_suite("rust", paths + ["tools/console/native/main.rs"]))

    def test_go_sdk_change_runs_go_and_conformance_only(self):
        paths = ["sdk/surface-go/client.go"]
        for suite in ("go", "conformance"):
            with self.subTest(suite=suite):
                self.assertTrue(ci_paths.needs_suite(suite, paths))
        for suite in ("rust", "apple-check", "python", "swift-codegen"):
            with self.subTest(suite=suite):
                self.assertFalse(ci_paths.needs_suite(suite, paths))

    def test_swift_sdk_change_runs_swift_codegen_and_conformance_only(self):
        paths = ["sdk/surface-swift/Sources/CogletSurface/Client.swift"]
        for suite in ("swift-codegen", "conformance"):
            with self.subTest(suite=suite):
                self.assertTrue(ci_paths.needs_suite(suite, paths))
        for suite in ("rust", "apple-check", "go", "python"):
            with self.subTest(suite=suite):
                self.assertFalse(ci_paths.needs_suite(suite, paths))

    def test_unknown_root_file_and_empty_diff_fail_closed(self):
        for paths in ([], [""], ["Cargo.toml"], ["Cargo.lock"], ["brand-new-dir/file.txt"]):
            for suite in ci_paths.SUITES:
                with self.subTest(suite=suite, paths=paths):
                    if suite == "flightdeck" and any(paths):
                        self.assertFalse(ci_paths.needs_suite(suite, paths))
                    else:
                        self.assertTrue(ci_paths.needs_suite(suite, paths))

    def test_ci_classifier_and_own_workflow_edits_fail_closed(self):
        for suite in ci_paths.SUITES:
            self.assertTrue(ci_paths.needs_suite(suite, ["scripts/ci/ci_paths.py"]))
        self.assertTrue(ci_paths.needs_suite("rust", [".github/workflows/rust.yml"]))
        self.assertTrue(ci_paths.needs_suite("go", [".github/workflows/go.yml"]))
        self.assertTrue(ci_paths.needs_suite("python", [".github/workflows/python.yml"]))
        self.assertTrue(ci_paths.needs_suite("apple-check", [".github/workflows/apple-check.yml"]))
        self.assertTrue(ci_paths.needs_suite("conformance", [".github/workflows/conformance.yml"]))
        self.assertTrue(ci_paths.needs_suite("swift-codegen", [".github/workflows/conformance.yml"]))

    def test_should_run_respects_events_and_git_diff(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            git = lambda *args: subprocess.run(
                ["git", "-C", str(repo), *args], check=True, text=True, capture_output=True
            ).stdout.strip()
            git("init", "-b", "main")
            git("config", "user.email", "test@example.com")
            git("config", "user.name", "Test")
            (repo / "docs").mkdir()
            (repo / "docs/a.md").write_text("v1\n")
            git("add", ".")
            git("commit", "-m", "base")
            base = git("rev-parse", "HEAD")

            (repo / "docs/a.md").write_text("v2\n")
            git("add", ".")
            git("commit", "-m", "docs only")
            head = git("rev-parse", "HEAD")

            for event in ("pull_request", "merge_group"):
                self.assertFalse(ci_paths.should_run("rust", event, repo, base, head))
                self.assertFalse(ci_paths.should_run("conformance", event, repo, base, head))
            for event in ("push", "workflow_call", "workflow_dispatch", ""):
                self.assertTrue(ci_paths.should_run("rust", event, repo, base, head))
            # Missing or bad SHAs fail closed.
            self.assertTrue(ci_paths.should_run("rust", "pull_request", repo, "", head))
            self.assertTrue(ci_paths.should_run("rust", "pull_request", repo, base, ""))
            self.assertTrue(ci_paths.should_run("rust", "pull_request", repo, "deadbeef", head))

    def test_flightdeck_selects_its_package_and_workflow_inputs(self):
        for path in (
            "surfaces/flightdeck-ui/index.mjs",
            "surfaces/flightdeck-ui/package-lock.json",
            "surfaces/flightdeck-ui/test/inspector.browser.mjs",
            ".github/workflows/docs.yml",
            ".npmrc",
        ):
            self.assertTrue(ci_paths.needs_suite("flightdeck", ["README.md", path]), path)
        self.assertFalse(ci_paths.needs_suite("flightdeck", ["tools/observer/test/example.test.mjs"]))

    def test_flightdeck_event_diffs_and_missing_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            def git(*args):
                return subprocess.run(
                    ["git", "-C", str(repo), *args], check=True, text=True, capture_output=True
                ).stdout.strip()

            git("init", "-b", "main")
            git("config", "user.email", "test@example.com")
            git("config", "user.name", "Test")
            flightdeck = repo / "surfaces/flightdeck-ui/index.mjs"
            flightdeck.parent.mkdir(parents=True)
            flightdeck.write_text("export {};")
            git("add", ".")
            git("commit", "-m", "base")
            base = git("rev-parse", "HEAD")
            (repo / "README.md").write_text("docs only")
            git("add", ".")
            git("commit", "-m", "docs")
            docs = git("rev-parse", "HEAD")
            git("rm", str(flightdeck))
            git("commit", "-m", "remove Flightdeck file")
            removed = git("rev-parse", "HEAD")

            for event in ("push", "pull_request", "merge_group"):
                self.assertFalse(ci_paths.should_run("flightdeck", event, repo, base, docs))
                self.assertTrue(ci_paths.should_run("flightdeck", event, repo, docs, removed))
                self.assertTrue(ci_paths.should_run("flightdeck", event, repo, docs, docs))
                self.assertTrue(ci_paths.should_run("flightdeck", event, repo, "0" * 40, docs))
                self.assertTrue(ci_paths.should_run("flightdeck", event, repo, base, ""))
            # Rewinding a branch removes the docs commit. Push compares both
            # endpoint trees, so it can prove the change is irrelevant.
            self.assertFalse(ci_paths.should_run("flightdeck", "push", repo, docs, base))
            self.assertTrue(ci_paths.should_run("flightdeck", "workflow_dispatch", repo, base, docs))

    def test_console_changes_select_docs_console_test_leg(self):
        for path in (
            "tools/console/live.py",
            "tools/console/tests/test_console.py",
            "tools/console/tests/test_live.py",
            # Shared live-export corpus also drives surfaces/observability-ui's adapter test.
            "tools/console/tests/live_export_corpus.json",
            "tools/console/tests/test_live_corpus.py",
            ".github/workflows/docs.yml",
            "scripts/ci/ci_inputs.py",
            # Console bundle-allowlist drift guard inputs.
            "surfaces/observability-ui/index.mjs",
            "surfaces/observability-ui/styles.css",
            "apps/softmax-mac/project.yml",
            "apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift",
        ):
            with self.subTest(path=path):
                self.assertTrue(ci_paths.needs_console_tests(["README.md", path]))
        for paths in (["README.md"], ["tools/observer/test/example.test.mjs"], ["crates/coglet-runtime/src/lib.rs"]):
            with self.subTest(paths=paths):
                self.assertFalse(ci_paths.needs_console_tests(paths))
        # Missing or empty diff evidence fails closed.
        self.assertTrue(ci_paths.needs_console_tests(None))
        self.assertTrue(ci_paths.needs_console_tests([]))
        # The workflow wires the selector to the unittest discovery command.
        docs = (ROOT / ".github/workflows/docs.yml").read_text()
        self.assertIn("needs_console_tests", docs)
        self.assertIn("python3 -m unittest discover -s tools/console/tests -p 'test_*.py' -v", docs)
        self.assertIn("RUN_CONSOLE_TESTS", docs)

    def test_docs_installs_the_rust_toolchain_only_explicitly(self):
        docs = (ROOT / ".github/workflows/docs.yml").read_text()
        self.assertIn("RUSTUP_AUTO_INSTALL: '0'", docs)
        self.assertEqual(docs.count("rustup toolchain install"), 1)
        self.assertLess(docs.index("rustup toolchain install"), docs.index("test_native_workspace.py"))

    def test_stability_conformance_call_keeps_a_distinct_concurrency_group(self):
        conformance = (ROOT / ".github/workflows/conformance-deep.yml").read_text()
        stability = (ROOT / ".github/workflows/stability.yml").read_text()
        self.assertIn("group: conformance-deep-${{ github.workflow }}-${{ github.event_name }}-", conformance)
        self.assertIn("uses: ./.github/workflows/conformance-deep.yml", stability)
        self.assertIn("stability-repeats:", stability)

    def test_coglet_mac_workflows_exclude_unrelated_changes(self):
        for name in ("swift.yml", "wamr-platforms.yml"):
            text = (ROOT / ".github/workflows" / name).read_text()
            self.assertIn("'!**/*.md'", text, name)
            self.assertNotIn("'conformance/**'", text, name)
            self.assertNotIn("'spec/**'", text, name)

    def test_wamr_paths_cover_builders_fixtures_and_release_workflow(self):
        workflow = (ROOT / ".github/workflows/wamr-platforms.yml").read_text()
        self.assertNotIn("  pull_request:\n", workflow)
        push = workflow.split("  push:\n", 1)[1].split("  workflow_dispatch:", 1)[0]
        for path in (
            ".github/workflows/apple-runtime-release.yml",
            "scripts/build-ios-runtime-xcframework.sh",
            "scripts/build-runtime-xcframework.sh",
            "scripts/ci/*armv7_dependencies.py",
            "crates/coglet-engine-wamr/**",
            "crates/coglet-worker-control/**",
            "coglets/factory/**",
            "conformance/abi-1.2/**",
            "rust-toolchain.toml",
        ):
            self.assertIn(f"      - '{path}'\n", push)
        self.assertTrue(push.rstrip().endswith("'!**/*.md'"))
        self.assertIn("'Cargo.lock'", push)

    def test_plain_run_values_stay_valid_yaml(self):
        # A colon before a space or the line end turns a plain scalar into a
        # mapping, and GitHub then rejects the whole workflow without running a job.
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            for number, line in enumerate(path.read_text().splitlines(), 1):
                key, found, value = line.partition("run: ")
                if found and key.strip() in ("", "-") and value[:1] not in ("", "|", ">", "'", '"'):
                    with self.subTest(workflow=path.name, line=number):
                        self.assertNotRegex(value.split(" #")[0], r":(\s|$)")

    def test_hub_work_host_paths_cover_every_local_hub_dependency(self):
        workflow = (ROOT / ".github/workflows/hub-work-host.yml").read_text()
        push = workflow.split("  push:\n", 1)[1].split("  pull_request:", 1)[0]
        pending, seen = [ROOT / "crates/coglet-hub"], set()
        while pending:
            crate = pending.pop().resolve()
            if crate in seen:
                continue
            seen.add(crate)
            manifest = tomllib.loads((crate / "Cargo.toml").read_text())
            for table in (manifest, *manifest.get("target", {}).values()):
                for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
                    pending.extend(crate / spec["path"] for spec in table.get(kind, {}).values()
                                   if isinstance(spec, dict) and "path" in spec)
        for crate in seen:
            top = crate.relative_to(ROOT).parts[0]
            with self.subTest(crate=crate.name):
                self.assertIn(f"      - '{top}/**'\n", push)
        self.assertIn("FEATURES: installed-work-host,private-ownership-foundation\n", workflow)

    def test_softmax_mac_ci_files_skip_unrelated_linux_suites(self):
        mac_ci_files = [
            ".github/workflows/softmax-mac.yml",
            ".github/workflows/softmax-mac-release.yml",
            "scripts/ci/softmax_mac_paths.py",
            "scripts/ci/test_softmax_mac_paths.py",
            "scripts/ci/test_ci_tree_hash_mac.py",
        ]
        for suite in ci_paths.SUITES:
            with self.subTest(suite=suite):
                self.assertFalse(ci_paths.needs_suite(suite, mac_ci_files))


if __name__ == "__main__":
    unittest.main()
