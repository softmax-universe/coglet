#!/usr/bin/env python3
"""Drift guard for the Softmax.app Console runtime asset set.

Three sources of truth must agree, otherwise the signed app serves a 404 for a
module and the Console renders blank while every Node/Python test stays green:

1. ``ConsoleSchemeHandler.allowedAssets`` in ``ConsoleWindow.swift``;
2. the ``Bundle observability-ui runtime assets`` post-build script in
   ``apps/softmax-mac/project.yml`` (``cp`` loop, ``inputFiles``, ``outputFiles``);
3. the transitive ``import ... from './x.mjs'`` graph of ``index.mjs`` (plus the
   inline ``host.mjs`` served by the scheme handler, which imports ``./index.mjs``).

Stdlib only: the Swift dictionary literal and the YAML script lines are
regex-parsed so no PyYAML dependency is needed.
"""
from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
UI_DIR = ROOT / "surfaces" / "observability-ui"
SWIFT = ROOT / "apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift"
PROJECT_YML = ROOT / "apps/softmax-mac/project.yml"
ENTRY = "index.mjs"
STEP_NAME = "Bundle observability-ui runtime assets"

# Files that live next to the runtime modules but must never ship in the app.
MUST_NOT_BUNDLE = (
    "console-adapter.mjs",
    "demo-fixture.mjs",
    "package.json",
    "README.md",
    "example.html",
    "test",
    "test/",
)

_SWIFT_DICT_RE = re.compile(
    r"allowedAssets\s*:\s*\[\s*String\s*:\s*String\s*\]\s*=\s*\[(?P<body>.*?)\n\s*\]",
    re.S,
)
_SWIFT_ENTRY_RE = re.compile(r'"(?P<name>[^"]+)"\s*:\s*"(?P<mime>[^"]+)"')
_STATIC_IMPORT_RE = re.compile(
    r"""(?:^|[;\n])\s*(?:import|export)\b[^'";]*?\bfrom\s*(['"])(?P<spec>[^'"]+)\1"""
    r"""|(?:^|[;\n])\s*import\s*(['"])(?P<bare>[^'"]+)\2"""
)
_DYNAMIC_IMPORT_RE = re.compile(r"(?<![\w$.])import\s*\(")
_LOCAL_SPEC_RE = re.compile(r"^\./[A-Za-z0-9_-]+\.mjs$")


def parse_swift_allowlist(source: str) -> set[str]:
    match = _SWIFT_DICT_RE.search(source)
    if not match:
        raise AssertionError("allowedAssets dictionary literal not found in ConsoleWindow.swift")
    return {m.group("name") for m in _SWIFT_ENTRY_RE.finditer(match.group("body"))}


def parse_yaml_bundle_step(text: str) -> dict[str, set[str]]:
    """Return cp-loop files, inputFiles and outputFiles basenames of the bundle step."""
    lines = text.splitlines()
    start = next((i for i, ln in enumerate(lines) if STEP_NAME in ln), None)
    if start is None:
        raise AssertionError(f"project.yml step {STEP_NAME!r} not found")
    indent = len(lines[start]) - len(lines[start].lstrip())
    block: list[str] = []
    for ln in lines[start + 1:]:
        if ln.strip() and (len(ln) - len(ln.lstrip())) <= indent - 2 and ln.lstrip().startswith("- "):
            break  # next postBuildScripts entry
        if ln.strip() and (len(ln) - len(ln.lstrip())) < indent:
            break  # left the postBuildScripts list
        block.append(ln)
    body = "\n".join(block)

    loop = re.search(r"for\s+\w+\s+in\s+(?P<files>[^;\n]+?)\s*;\s*do", body)
    if not loop:
        raise AssertionError("cp loop (`for f in ...; do`) not found in bundle step")
    cp_files = set(loop.group("files").split())

    def listed(key: str) -> set[str]:
        section = re.search(rf"^\s*{key}:\s*\n(?P<items>(?:\s*-\s+.*\n?)+)", body, re.M)
        if not section:
            raise AssertionError(f"{key} not found in bundle step")
        items = re.findall(r"^\s*-\s+(.+?)\s*$", section.group("items"), re.M)
        return {item.rsplit("/", 1)[-1] for item in items}

    return {"cp": cp_files, "inputs": listed("inputFiles"), "outputs": listed("outputFiles")}


def import_specifiers(source: str) -> list[str]:
    specs = []
    for m in _STATIC_IMPORT_RE.finditer(source):
        specs.append(m.group("spec") or m.group("bare"))
    return specs


def import_closure(read, entry: str) -> set[str]:
    """Transitive closure of './x.mjs' imports starting at `entry` (inclusive)."""
    seen: set[str] = set()
    todo = [entry]
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        seen.add(name)
        for spec in import_specifiers(read(name)):
            if _LOCAL_SPEC_RE.match(spec):
                todo.append(spec[2:])
    return seen


def find_drift(
    swift_assets: set[str],
    yaml_step: dict[str, set[str]],
    closure: set[str],
    existing: set[str],
) -> list[str]:
    """Return human-readable drift problems; empty means all sources agree."""
    problems: list[str] = []
    missing = closure - swift_assets
    if missing:
        problems.append(f"imported by index.mjs graph but not in Swift allowedAssets: {sorted(missing)}")
    for label, files in (
        ("project.yml cp loop", yaml_step["cp"]),
        ("project.yml inputFiles", yaml_step["inputs"]),
        ("project.yml outputFiles", yaml_step["outputs"]),
    ):
        if files != swift_assets:
            problems.append(
                f"Swift allowedAssets != {label}: "
                f"only in Swift={sorted(swift_assets - files)}, only in {label}={sorted(files - swift_assets)}"
            )
    absent = swift_assets - existing
    if absent:
        problems.append(f"allowlisted but missing from surfaces/observability-ui/: {sorted(absent)}")
    widened = swift_assets & set(MUST_NOT_BUNDLE)
    if widened:
        problems.append(f"must-not-bundle files present in allowlist: {sorted(widened)}")
    return problems


class BundleAllowlistTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.swift = parse_swift_allowlist(SWIFT.read_text(encoding="utf-8"))
        cls.yaml = parse_yaml_bundle_step(PROJECT_YML.read_text(encoding="utf-8"))
        cls.closure = import_closure(lambda n: (UI_DIR / n).read_text(encoding="utf-8"), ENTRY)
        cls.existing = {p.name for p in UI_DIR.iterdir()}

    def test_import_closure_is_allowlisted(self):
        self.assertLessEqual(self.closure, self.swift, sorted(self.closure - self.swift))
        self.assertIn(ENTRY, self.closure)
        self.assertGreater(len(self.closure), 1)

    def test_swift_yaml_and_closure_agree(self):
        for label, files in self.yaml.items():
            with self.subTest(source=label):
                self.assertEqual(
                    self.swift, files,
                    f"only in Swift={sorted(self.swift - files)}, only in project.yml {label}={sorted(files - self.swift)}",
                )
        self.assertEqual(find_drift(self.swift, self.yaml, self.closure, self.existing), [])

    def test_allowlisted_files_exist(self):
        self.assertLessEqual(self.swift, self.existing, sorted(self.swift - self.existing))

    def test_unbundled_files_stay_out_of_allowlist(self):
        for name in MUST_NOT_BUNDLE:
            with self.subTest(name=name):
                self.assertNotIn(name, self.swift)
                self.assertNotIn(name, self.yaml["cp"])
        # The excluded files really exist, so this guard is not vacuous.
        for name in ("console-adapter.mjs", "demo-fixture.mjs", "example.html"):
            self.assertIn(name, self.existing)
        self.assertFalse(any(name.startswith("test") or "/" in name for name in self.swift))

    def test_allowlisted_modules_use_only_flat_static_local_imports(self):
        for name in sorted(self.swift):
            if not name.endswith(".mjs"):
                continue
            with self.subTest(module=name):
                source = (UI_DIR / name).read_text(encoding="utf-8")
                self.assertIsNone(_DYNAMIC_IMPORT_RE.search(source), "dynamic import() is not allowed")
                for spec in import_specifiers(source):
                    self.assertRegex(spec, _LOCAL_SPEC_RE, f"{name} imports non-flat specifier {spec!r}")

    # -- negative controls: prove the checker detects drift ---------------------

    SWIFT_OK = (
        'private static let allowedAssets: [String: String] = [\n'
        '    "index.mjs": "text/javascript; charset=utf-8",\n'
        '    "model.mjs": "text/javascript; charset=utf-8",\n'
        '    "styles.css": "text/css; charset=utf-8",\n'
        ']\n'
    )
    YAML_OK = (
        "    postBuildScripts:\n"
        "      - name: Bundle observability-ui runtime assets\n"
        "        script: |\n"
        "          set -euo pipefail\n"
        "          for f in index.mjs model.mjs styles.css; do\n"
        '            cp "$SRCROOT/$f" "$DST/$f"\n'
        "          done\n"
        "        inputFiles:\n"
        "          - $(SRCROOT)/../../surfaces/observability-ui/index.mjs\n"
        "          - $(SRCROOT)/../../surfaces/observability-ui/model.mjs\n"
        "          - $(SRCROOT)/../../surfaces/observability-ui/styles.css\n"
        "        outputFiles:\n"
        "          - $(TARGET_BUILD_DIR)/Resources/observability-ui/index.mjs\n"
        "          - $(TARGET_BUILD_DIR)/Resources/observability-ui/model.mjs\n"
        "          - $(TARGET_BUILD_DIR)/Resources/observability-ui/styles.css\n"
        "      - name: Next step\n"
        "        outputFiles:\n"
        "          - $(TARGET_BUILD_DIR)/other\n"
    )
    MODULES = {
        "index.mjs": "import { a } from './model.mjs';\nexport const x = a;\n",
        "model.mjs": "export const a = 1;\n",
    }

    def _drift(self, swift: str, yaml: str, modules: dict[str, str]) -> list[str]:
        closure = import_closure(modules.__getitem__, ENTRY)
        existing = set(modules) | {"styles.css"}
        return find_drift(parse_swift_allowlist(swift), parse_yaml_bundle_step(yaml), closure, existing)

    def test_negative_control_synthetic_snippets_agree(self):
        self.assertEqual(self._drift(self.SWIFT_OK, self.YAML_OK, self.MODULES), [])

    def test_negative_control_new_import_missing_from_swift(self):
        modules = dict(self.MODULES, **{"index.mjs": "import './model.mjs';\nimport { z } from './extra.mjs';\n",
                                         "extra.mjs": "export const z = 1;\n"})
        problems = self._drift(self.SWIFT_OK, self.YAML_OK, modules)
        self.assertTrue(any("extra.mjs" in p and "allowedAssets" in p for p in problems), problems)

    def test_negative_control_file_missing_from_yaml_cp_loop(self):
        yaml = self.YAML_OK.replace("for f in index.mjs model.mjs styles.css", "for f in index.mjs styles.css")
        problems = self._drift(self.SWIFT_OK, yaml, self.MODULES)
        self.assertTrue(any("cp loop" in p and "model.mjs" in p for p in problems), problems)

    def test_negative_control_file_missing_from_yaml_inputs_and_outputs(self):
        yaml = self.YAML_OK.replace("          - $(SRCROOT)/../../surfaces/observability-ui/model.mjs\n", "")
        problems = self._drift(self.SWIFT_OK, yaml, self.MODULES)
        self.assertTrue(any("inputFiles" in p and "model.mjs" in p for p in problems), problems)
        yaml = self.YAML_OK.replace("          - $(TARGET_BUILD_DIR)/Resources/observability-ui/model.mjs\n", "")
        problems = self._drift(self.SWIFT_OK, yaml, self.MODULES)
        self.assertTrue(any("outputFiles" in p and "model.mjs" in p for p in problems), problems)

    def test_negative_control_widened_allowlist_and_missing_file(self):
        swift = self.SWIFT_OK.replace(']\n', '    "demo-fixture.mjs": "text/javascript",\n]\n')
        problems = self._drift(swift, self.YAML_OK, self.MODULES)
        self.assertTrue(any("must-not-bundle" in p and "demo-fixture.mjs" in p for p in problems), problems)
        self.assertTrue(any("missing from surfaces/observability-ui" in p for p in problems), problems)

    def test_negative_control_import_specifier_scanner(self):
        self.assertEqual(import_specifiers("import { a } from './a.mjs';\nexport * from \"./b.mjs\";\n"),
                         ["./a.mjs", "./b.mjs"])
        self.assertEqual(import_specifiers("import {\n  a,\n  b,\n} from './m.mjs';\n"), ["./m.mjs"])
        self.assertEqual(import_specifiers("import 'side-effect';\nimport x from 'pkg';\n"), ["side-effect", "pkg"])
        self.assertIsNotNone(_DYNAMIC_IMPORT_RE.search("const m = await import('./x.mjs');"))
        self.assertIsNone(_DYNAMIC_IMPORT_RE.search("// reimport(x)\nconst important = 1;"))


if __name__ == "__main__":
    unittest.main()
