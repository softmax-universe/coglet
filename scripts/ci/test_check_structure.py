"""Stdlib-only regression tests for the architectural dependency/authority guard."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_structure.py"


class StructureTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="s6-structure-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def package(self, path, name, extra="", source=""):
        directory = self.root / path
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "Cargo.toml").write_text(
            f'[package]\nname = "{name}"\nversion = "0.1.0"\n' + extra
        )
        (directory / "src").mkdir(exist_ok=True)
        (directory / "src/lib.rs").write_text(source)

    def run_guard(self, expected=0, root=None):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(root or self.root)],
            text=True, capture_output=True,
        )
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        return result.stdout + result.stderr

    def test_current_repository_passes(self):
        self.run_guard(root=ROOT)

    def test_illegal_target_dev_dependency_alias_fails(self):
        self.package("crates/coglet-hub", "coglet-hub")
        self.package("sdk/guest-rust", "coglet-guest-rust", '''
[target.'cfg(unix)'.dev-dependencies]
router = { package = "coglet-hub", path = "../../crates/coglet-hub" }
''')
        self.assertIn("coglet-guest-rust -> coglet-hub", self.run_guard(1))

    def test_workspace_inheritance_and_indirect_dependency_fail(self):
        (self.root / "Cargo.toml").write_text('''[workspace]
members = ["crates/*"]
[workspace.dependencies]
helper = { path = "crates/helper" }
''')
        self.package("crates/coglet-llm", "coglet-llm")
        self.package("crates/helper", "helper", '''[dependencies]
llm = { package = "coglet-llm", path = "../coglet-llm" }
''')
        self.package("crates/coglet-engine-new", "coglet-engine-new", '''[dependencies]
helper.workspace = true
''')
        self.assertIn("coglet-engine-new -> helper -> coglet-llm", self.run_guard(1))

    def test_types_and_actors_are_leaf_contracts(self):
        for name in ("coglet-types", "coglet-actors"):
            for dep_kind in ("dependencies", "build-dependencies", "dev-dependencies"):
                with self.subTest(name=name, dep_kind=dep_kind):
                    self.package("crates/helper", "helper")
                    self.package(f"crates/{name}", name, f'''[{dep_kind}]
helper = {{ path = "../helper" }}
''')
                    self.assertIn(f"{name} -> helper", self.run_guard(1))

    def test_each_promised_boundary_rejects_direct_dependencies(self):
        cases = [
            ("sdk/fast-loop", "coglet-fast-loop", "coglet-llm"),
            ("sdk/memory", "coglet-memory", "coglet-hub"),
            ("sdk/skills", "coglet-skills", "coglet-hub"),
            ("sdk/skills", "coglet-skills", "coglet-llm"),
            ("crates/coglet-engine-wamr", "coglet-engine-wamr", "coglet-llm"),
            ("sim/coglet-gate", "coglet-gate", "coglet-hub"),
            ("sim/coglet-gate", "coglet-gate", "coglet-llm"),
        ]
        for directory, source, target in cases:
            with self.subTest(source=source, target=target):
                self.package(f"crates/{target}", target)
                self.package(directory, source, f'''[dependencies]
alias = {{ package = "{target}", path = "../../crates/{target}" }}
''')
                self.assertIn(f"{source} -> {target}", self.run_guard(1))

    def test_dev_harness_is_not_a_production_dependency_escape(self):
        self.package("crates/coglet-hub", "coglet-hub")
        self.package("crates/harness", "harness", '[dependencies]\ncoglet-hub = { path = "../coglet-hub" }\n')
        self.package("sdk/guest-rust", "coglet-guest-rust", '[dev-dependencies]\nharness = { path = "../../crates/harness" }\n')
        self.run_guard()
        self.package("sdk/guest-rust", "coglet-guest-rust", '[dependencies]\nharness = { path = "../../crates/harness" }\n')
        self.assertIn("coglet-guest-rust -> harness -> coglet-hub", self.run_guard(1))

    def test_future_slices_and_standalone_coglets_pass(self):
        self.package("crates/coglet-types", "coglet-types")
        self.package("crates/coglet-llm", "coglet-llm")
        self.package("crates/coglet-hub", "coglet-hub")
        gate = self.root / "crates/coglet-hub/src/gate"
        gate.mkdir()
        (gate / "mod.rs").write_text("use coglet_types::sealed::GateSealer;\n")
        self.package("coglets/fast-loop", "fast-loop")
        self.run_guard()

    def test_unauthorized_token_alias_and_seal_fail(self):
        for source in (
            "use coglet_types::sealed::GateSealer as Authority;",
            "coglet_types::sealed::AcceptedPolicyPatch::seal(&authority, body);",
            "GateAttestation :: seal(&authority, body);",
            "use coglet_types::sealed::OptimizerSealer;",
            "use coglet_types::sealed::AcceptedPolicyPatch as P; P::seal(&authority, body);",
            "type A = coglet_types::sealed::GateAttestation; <A>::seal(&authority, body);",
        ):
            with self.subTest(source=source):
                self.package("coglets/rogue", "rogue", source=source)
                self.assertIn("unauthorized", self.run_guard(1))

    def test_retired_optimizer_has_no_sealing_rights(self):
        self.package("crates/coglet-optimizer", "coglet-optimizer", source="OptimizerSealer::acquire();")
        self.assertIn("unauthorized", self.run_guard(1))

    def test_authority_name_spoof_at_wrong_path_fails(self):
        self.package("coglets/rogue", "coglet-gate", source="GateSealer::acquire();")
        self.assertIn("unauthorized", self.run_guard(1))

    def test_orphan_source_is_not_ignored(self):
        (self.root / "rogue.rs").write_text("GateSealer::acquire();")
        self.assertIn("unauthorized", self.run_guard(1))

    def test_types_tests_may_seal(self):
        self.package("crates/coglet-types", "coglet-types", source="GateSealer::acquire(); OptimizerSealer::acquire();")
        self.run_guard()

    def test_production_cycle_fails_but_dev_cycle_is_permitted(self):
        self.package("crates/a", "a", '[dependencies]\nb = { path = "../b" }\n')
        self.package("crates/b", "b", '[dev-dependencies]\na = { path = "../a" }\n')
        self.run_guard()
        self.package("crates/b", "b", '[dependencies]\na = { path = "../a" }\n')
        self.assertIn("cycle", self.run_guard(1))

    def test_case_only_directory_collision_fails(self):
        (self.root / "face/Tests").mkdir(parents=True)
        if (self.root / "face/tests").exists():
            self.skipTest("needs a case-sensitive filesystem")
        (self.root / "face/tests").mkdir()
        (self.root / "face/Tests/a.swift").write_text("")
        (self.root / "face/tests/b.c").write_text("")
        self.assertIn("case-only path collision: face/Tests, face/tests", self.run_guard(1))

    def idea(self, name, status, row_status=None, table=True):
        ideas = self.root / "docs/ideas"
        ideas.mkdir(parents=True, exist_ok=True)
        (ideas / f"{name}.md").write_text(f"---\nstatus: {status}\npriority: low\n---\n\n# T\n")
        readme = ideas / "README.md"
        row = f"| [T]({name}.md) | `{row_status or status}` | low | - | x |\n" if table else ""
        old = readme.read_text() if readme.exists() else "| Idea | Status |\n| --- | --- |\n"
        readme.write_text(old + row)

    def test_ideas_index_matching_status_passes(self):
        self.idea("a", "idea")
        self.idea("b", "in-progress")
        self.run_guard()

    def test_ideas_index_drift_and_bad_status_fail(self):
        self.idea("a", "shipped", row_status="idea")
        self.assertIn("README status 'idea' != frontmatter 'shipped'", self.run_guard(1))

    def test_ideas_index_unknown_status_and_missing_row_fail(self):
        self.idea("a", "done")
        self.idea("b", "idea", table=False)
        out = self.run_guard(1)
        self.assertIn("not in allowed set", out)
        self.assertIn("b.md: missing from docs/ideas/README.md table", out)


if __name__ == "__main__":
    unittest.main()