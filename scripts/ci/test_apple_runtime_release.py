"""Regression controls for Apple release routing and publication custody."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = (ROOT / ".github/workflows/apple-runtime-release.yml").read_text()


class AppleRuntimeRelease(unittest.TestCase):
    def test_tag_routes_to_exactly_one_platform(self):
        select = WORKFLOW.split("id: select\n", 1)[1].split("\n  framework:", 1)[0]
        script = textwrap.dedent(select.split("run: |\n", 1)[1])
        for event, ref, platforms in (
            ("push", "refs/tags/ios-runtime-v1.0.0", ["ios"]),
            ("push", "refs/tags/macos-runtime-v1.0.0", ["macos"]),
            ("push", "refs/heads/main", ["ios", "macos"]),
            ("pull_request", "refs/pull/2/merge", None),
            ("workflow_dispatch", "refs/heads/main", ["ios", "macos"]),
            ("workflow_dispatch", "refs/tags/ios-runtime-v1.0.0", ["ios"]),
            ("workflow_dispatch", "refs/tags/macos-runtime-v1.0.0", ["macos"]),
            ("workflow_dispatch", "refs/tags/v1.0.0", None),
            ("push", "refs/tags/v1.0.0", None),
            ("push", "refs/heads/ios-runtime-v1.0.0", None),
        ):
            with self.subTest(event=event, ref=ref), tempfile.TemporaryDirectory() as tmp:
                output = Path(tmp) / "outputs"
                run = subprocess.run(
                    ["bash", "-c", script],
                    env={**os.environ, "GITHUB_EVENT_NAME": event, "GITHUB_REF": ref, "GITHUB_OUTPUT": str(output)},
                    capture_output=True,
                )
                if platforms is None:
                    self.assertNotEqual(run.returncode, 0)
                    self.assertFalse(output.exists())
                    continue
                self.assertEqual(run.returncode, 0, run.stderr)
                fields = dict(line.split("=", 1) for line in output.read_text().splitlines())
                self.assertEqual(json.loads(fields["platforms"]), platforms)
                self.assertEqual(fields.get("platform"), platforms[0] if len(platforms) == 1 else None)

    def test_matrix_and_publication_share_selection_and_attempt(self):
        framework, publish = WORKFLOW.split("\n  publish:\n")
        self.assertIn("platform: ${{ fromJSON(needs.select.outputs.platforms) }}", framework)
        self.assertIn("name: sealed-${{ matrix.platform }}-runtime-attempt-${{ github.run_attempt }}", framework)
        self.assertIn("if: github.event_name == 'push' && github.ref_type == 'tag'", publish)
        self.assertIn("needs: [select, framework]", publish)
        self.assertIn("name: sealed-${{ needs.select.outputs.platform }}-runtime-attempt-${{ github.run_attempt }}", publish)
        self.assertEqual(WORKFLOW.count("ref: ${{ github.sha }}"), 2)
        sequence = (
            "verify --out dist",
            "git fetch origin",
            "git merge-base --is-ancestor",
            "gh release create",
            "--draft --latest=false",
            "gh release download",
            "cmp dist/SHA256SUMS downloaded/SHA256SUMS",
            "verify --out downloaded",
            "--draft=false --prerelease=true --latest=false",
        )
        positions = [publish.index(token) for token in sequence]
        self.assertEqual(positions, sorted(positions))


if __name__ == "__main__":
    unittest.main()
