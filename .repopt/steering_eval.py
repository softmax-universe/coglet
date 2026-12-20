#!/usr/bin/env python3
"""Owner-trusted pure-stdlib steering & directional probe evaluator for softmax-universe/coglet."""
from __future__ import annotations

import argparse
import datetime
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
QUARANTINE_SCRIPT = ROOT / "scripts" / "ci" / "quarantine.py"
QUARANTINE_TOML = ROOT / "ci" / "quarantine.toml"
POP_QUIZ_JSONL = ROOT / ".repopt" / "pop-quiz.jsonl"
ACTIVE_SPECS_DIR = ROOT / "docs" / "specs" / "active"
REQUIRED_SPEC_SECTIONS = (
    "1. Problem",
    "2. Black-Box",
    "3. Executable",
    "4. Subsystem",
    "5. Decomposition",
)


def _load_quarantine_module(script_path: Path = QUARANTINE_SCRIPT):
    spec = importlib.util.spec_from_file_location("coglet_ci_quarantine", script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Unable to load {script_path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def verify_negative_control(qmod) -> bool:
    try:
        with tempfile.TemporaryDirectory() as td:
            bad_card = Path(td) / "bad_card.toml"
            bad_card.write_text(
                '[[rust]]\nid = "foo::bar"\ncard = "not_a_card"\nsince = 2026-12-01\nreason = "flaky"\n',
                encoding="utf-8",
            )
            rejected = False
            try:
                qmod.load(bad_card)
            except ValueError:
                rejected = True
            if not rejected:
                return False

            debt_file = Path(td) / "debt.toml"
            debt_file.write_text(
                '[[rust]]\nid = "suite::flaky_case"\ncard = "t_0123456789abcdef"\nsince = 2026-11-01\nreason = "race"\n',
                encoding="utf-8",
            )
            parsed = qmod.load(debt_file)
            total = sum(len(parsed[k]) for k in qmod.KINDS)
            stale = qmod.expired(parsed, datetime.date(2026, 12, 18))
            debt = total + 3 * len(stale)
            return total == 1 and len(stale) == 1 and debt == 4
    except Exception:
        return False


def evaluate_repo(root: Path = ROOT, *, today: datetime.date | None = None) -> dict[str, Any]:
    today = today or datetime.date.today()
    q_script = root / "scripts" / "ci" / "quarantine.py"
    qmod = None
    neg_ok = False
    q_err = ""
    if not q_script.is_file():
        q_err = f"quarantine_module_missing: {q_script}"
    else:
        try:
            qmod = _load_quarantine_module(q_script)
            neg_ok = verify_negative_control(qmod)
        except Exception as exc:
            q_err = f"quarantine_module_error: {exc}"
            neg_ok = False

    q_file = root / "ci" / "quarantine.toml"
    t0_ok = False
    total_quarantined = 0
    expired_entries: list[tuple[str, dict[str, Any]]] = []
    quarantined_ids: list[str] = []
    if qmod is not None and q_file.is_file():
        try:
            q_data = qmod.load(q_file)
            total_quarantined = sum(len(q_data[k]) for k in qmod.KINDS)
            expired_entries = qmod.expired(q_data, today)
            for k in qmod.KINDS:
                for entry in q_data[k]:
                    quarantined_ids.append(f"{k}:{entry['id']}({entry['card']})")
            t0_ok = neg_ok and len(expired_entries) == 0
        except Exception as exc:
            q_err = str(exc)
            t0_ok = False

    quiz_file = root / ".repopt" / "pop-quiz.jsonl"
    quiz_ok = False
    quiz_count = 0
    if quiz_file.is_file():
        try:
            rows = [json.loads(line) for line in quiz_file.read_text(encoding="utf-8").splitlines() if line.strip()]
            quiz_count = len(rows)
            quiz_ok = quiz_count >= 8 and all(
                isinstance(r, dict) and r.get("id") and r.get("question") and r.get("answer_rubric")
                for r in rows
            )
        except Exception:
            quiz_ok = False

    specs_dir = root / "docs" / "specs" / "active"
    bad_specs: list[str] = []
    if specs_dir.is_dir():
        for sp in sorted(specs_dir.glob("*.md")):
            if sp.name == "README.md":
                continue
            try:
                txt = sp.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                bad_specs.append(sp.name)
                continue
            if any(sec not in txt for sec in REQUIRED_SPEC_SECTIONS):
                bad_specs.append(sp.name)
    t1_ok = quiz_ok and not bad_specs

    debt_score = total_quarantined + 3 * len(expired_entries)
    t2_ok = t0_ok and total_quarantined == 0

    receipt = {
        "quarantine_schema_and_freshness": t0_ok,
        "quiz_and_active_specs_hygiene": t1_ok,
        "zero_quarantine_debt": t2_ok,
        "negative_control_verified": neg_ok,
    }
    passed = all(receipt.values())

    observations = [
        {
            "id": "obs-coglet-hygiene-t0",
            "scope": "repo_gate",
            "kind": "transition",
            "transition": 0,
            "outcome": "pass" if t0_ok else "fail",
            "instrumentation_verified": neg_ok,
            "evidence": (
                f"Transition 0 passed: ci/quarantine.toml valid with 0 expired entries ({total_quarantined} active)"
                if t0_ok
                else f"Transition 0 failed: neg_ok={neg_ok} expired={len(expired_entries)} err={q_err or 'missing_or_expired'}"
            ),
        },
        {
            "id": "obs-coglet-hygiene-t1",
            "scope": "repo_gate",
            "kind": "transition",
            "transition": 1,
            "outcome": "pass" if t1_ok else "fail",
            "instrumentation_verified": True,
            "evidence": (
                f"Transition 1 passed: pop-quiz rows={quiz_count} (>=8) and 0 malformed active specs"
                if t1_ok
                else f"Transition 1 failed: quiz_ok={quiz_ok} (rows={quiz_count}), bad_specs={bad_specs}"
            ),
        },
        {
            "id": "obs-coglet-hygiene-t2",
            "scope": "repo_gate",
            "kind": "transition",
            "transition": 2,
            "outcome": "pass" if t2_ok else "fail",
            "instrumentation_verified": neg_ok,
            "evidence": (
                "Transition 2 passed: 0 quarantined tests in ci/quarantine.toml"
                if t2_ok
                else f"Transition 2 failed: {total_quarantined} quarantined test(s) remain ({', '.join(quarantined_ids[:8])})"
            ),
        },
        {
            "id": "obs-coglet-hygiene-compound",
            "scope": "repo_gate",
            "kind": "compound",
            "outcome": "pass" if passed else "fail",
            "receipt": receipt,
            "evidence": (
                "Compound quarantine_and_hygiene_v1 passed with 0 quarantine debt and verified negative control"
                if passed
                else f"Compound quarantine_and_hygiene_v1 failed (debt={debt_score}, neg={neg_ok})"
            ),
        },
    ]
    return {
        "passed": passed,
        "debt_score": debt_score,
        "negative_control_verified": neg_ok,
        "quarantine_valid": neg_ok and q_file.is_file() and not q_err,
        "observations": observations,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true", help="Emit repoptimizer steering observation JSON")
    parser.add_argument("--probe-metric", action="store_true", help="Emit METRIC=<quarantine_debt_count>")
    args = parser.parse_args(argv)

    res = evaluate_repo(ROOT)
    if args.probe_metric:
        if not res["negative_control_verified"] or not res["quarantine_valid"]:
            print("ERROR: quarantine manifest invalid or negative control failed", file=sys.stderr)
            return 1
        print(f"METRIC={res['debt_score']}")
        return 0
    if args.json:
        tested_sha = subprocess.check_output(
            ["git", "-C", str(ROOT), "rev-parse", "HEAD"], text=True
        ).strip()
        print(
            json.dumps(
                {
                    "evaluator": "quarantine_and_hygiene_v1",
                    "tested_sha": tested_sha,
                    "observations": res["observations"],
                }
            )
        )
        return 0
    parser.error("Specify --json or --probe-metric")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
