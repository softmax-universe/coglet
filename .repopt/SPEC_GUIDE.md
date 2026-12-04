# Optimizable Repository & Specification Guide (`coglet`)

This repository is structured for **autonomous, spec-driven development and continuous optimization** (`version: 2`) coordinated by its standing Hermes Repo Manager session (`project_inbox_coglet`) on Aurora Kanban (`lane = coglet`), with normative protocol specs (`spec/`), executable slice specs (`docs/specs/`), idea ledgers (`docs/ideas/`), role prompts (`.repopt/roles/`), scanner lenses (`.repopt/lenses/`), pop-quiz rubrics ([`.repopt/pop-quiz.jsonl`](pop-quiz.jsonl)), and compounding operational memory (`.repopt/notes/`) stored directly in **Git**.

---

## 1. Where Specs Live & Their Lifecycle

`coglet` separates frozen/normative wire & ABI contracts from multi-slice implementation specs and 1-page optimization candidates:

- **Normative protocol & ABI specs (`spec/` + `docs/adr/`):** `spec/` is the source of truth for wire frames, CBOR/CDDL schemas, Wasm ABI, capabilities, and golden fixtures (`spec/` is a protected path in [`.repopt/repo-loop.yaml`](repo-loop.yaml)). Per Ground Rule 4 ([`AGENTS.md`](../AGENTS.md) / [`docs/plan.md`](../docs/plan.md)), file an ADR in `docs/adr/NNNN-*.md` **only** when making a breaking change to a frozen wire protocol, Wasm ABI, or security/privacy boundary.
- **Continuous optimization candidates (`docs/ideas/<slug>.md` + GitHub Issue `idea`):** Bite-sized (1-PR) improvements, refactors, performance wins, and cross-repo borrows governed by [`OPTIMIZE.md`](../OPTIMIZE.md). Preserves `passed`, `weak-evidence`, and `rejected` outcomes in Git so Scouts and workers never repeat dead ends.
- **Multi-slice executable specifications (`docs/specs/`):**
  - `docs/specs/proposed/YYYY-MM-DD-<slug>.md` — **Unapproved proposals** scored by the cold Critic ([`roles/critic.md`](roles/critic.md)) with `repopt base-rates` and routed via `repopt propose route`. Unambiguous wins within `approvals.auto_approve_limits` (`<= $15` p90, `<= 2` slices, `<= 90m` p90, `<= 2` subsystems, zero `protected_paths`) auto-promote; larger, human-fork, or protected-path proposals wait on a 4-part Offer Brief in `aurora_asks`.
  - `docs/specs/active/<slug>.md` — **Approved specs** decomposed via `repopt decompose <spec> --cp-url $HERMES_AURORA_CP_URL --post-cards` into dependency-serialized `builder` cards.
  - `docs/specs/implemented/<slug>.md` — **Verified & landed specs** closed out with empirical `actuals:` via `repopt propose closeout` once an unsteered Blind-First 3-Axis Judge confirms all acceptance criteria hold on `main`.

---

## 2. How to Write an Optimizable Spec (5 Required Sections)

Every spec in `docs/specs/{proposed,active}/` **must** be written as a black-box contract so an unsteered **Blind-First Judge** (`repopt review-bundle`) can test an implementation *before* reading the worker's diff or unit tests:

1. **`## 1. Problem & Measurable Target`**
   - State the concrete defect, latency/footprint metric, or protocol/runtime capability being added, and the measurable before/after bar. Avoid vague prose ("clean up X", "harden Y").
2. **`## 2. Black-Box Behavioral Contract & Edge Cases`**
   - Exact wire frames, Wasm host/guest calls, CLI/SDK signatures, state-hash/determinism invariants, refusal/error behavior, and explicit **Non-Goals**.
   - Keep Wasm guests (`sdk/fast-loop/`, `sdk/guest-rust/`, `sdk/memory/`, `coglets/`) pure and capability-scoped while keeping transport/credentials in router and adapters ([ADR-0020](../docs/adr/0020-vocabulary.md), [ADR-0031](../docs/adr/0031-manage-port-and-filesystem-patches.md), [ADR-0049](../docs/adr/0049-softmax-mac-companion-adapters.md)).
3. **`## 3. Executable Acceptance / Blind-Check Command`**
   - Exact shell command(s) (e.g., `conformance/run ...`, `cargo test --locked -p ...`, `uv run --locked pytest ...`, `swift test --package-path ...`) that exit `0` iff the contract holds on a clean checkout.
4. **`## 4. Subsystem Touch-Set`**
   - Name the subsystem(s) from [`.repopt/repo-loop.yaml`](repo-loop.yaml) (`rust_runtime`, `wasm_guests`, `conformance`, `python_sdk_sim`, `go_sdk`, `apple_swift`, `spec_docs`) and note whether any shared root file (`Cargo.toml`, `.github/workflows/`, `conformance/` layout) requires Ground Rule 7 coordination.
5. **`## 5. Decomposition Slices`**
   - 1 to $N$ small, independently verifiable PR slices. Follow the **two-tier DAG split**: implementation/PR slices depend only on frozen contract/spec slices or `git_ancestor` on `main` (never live daemon deploys or `Softmax.app` DMG releases); keep live runtime/release cutover edges on dedicated rollup cards.

---

## 3. Three-Altitude Git Memory & Pop-Quiz Bank

Durable operational knowledge lives in Git rather than dying inside closed Kanban card threads:

- **[`.repopt/notes/project.md`](notes/project.md)** — Repo-wide architecture boundaries, normative `spec/` precedence, crate layering (`scripts/check_structure.py`), disposable Cargo profile rules, two-tier DAG hygiene, and merge-queue rules.
- **[`.repopt/notes/worker.md`](notes/worker.md)** — Implementation craft for `coglet` builders (`one_card_per_pr: true`, single-subsystem discipline, `lychee --offline` link hygiene, disposable `CARGO_TARGET_DIR` cleanup, tiered `max_runs`).
- **[`.repopt/notes/judge.md`](notes/judge.md)** — Step 0 unsteered `repopt review-bundle` 3-axis verification (`AXIS_1_FAITHFUL`, `AXIS_2_IMPACT`, `AXIS_3_REPO`), mock/real parity checks, and `gh pr merge <pr> --merge` (never `--delete-branch`).
- **[`.repopt/pop-quiz.jsonl`](pop-quiz.jsonl)** — Append-only operational invariants bank (`id`, `question`, `answer_rubric`); append recurring `session-digest` traps without deduplicating repeat misses (`repopt doctor . --quiz`).

**Maintenance rule:** Update `.repopt/notes/*.md` in the same commit/PR whenever repo invariants change, and keep each note file under `4,000` tokens.
