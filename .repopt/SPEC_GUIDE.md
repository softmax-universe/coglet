# Optimizable Repository & Specification Guide (`coglet`)

This repository is structured for **autonomous, spec-driven development and continuous optimization** coordinated by its standing Hermes Repo Manager session (`project_inbox_coglet`) on Aurora Kanban (`lane = coglet`), with normative protocol specs (`spec/`), executable slice specs (`docs/specs/`), idea ledgers (`docs/ideas/`), and compounding operational memory (`.repopt/notes/`) stored directly in **Git**.

---

## 1. Where Specs Live & Their Lifecycle

`coglet` separates frozen/normative wire & ABI contracts from multi-slice implementation specs and 1-page optimization candidates:

- **Normative protocol & ABI specs (`spec/` + `docs/adr/`):** `spec/` is the source of truth for wire frames, CBOR/CDDL schemas, Wasm ABI, capabilities, and golden fixtures. Per Ground Rule 4 (`AGENTS.md` / [docs/plan.md](../docs/plan.md)), file an ADR in `docs/adr/NNNN-*.md` **only** when making a breaking change to a frozen wire protocol, Wasm ABI, or security/privacy boundary.
- **Continuous optimization candidates (`docs/ideas/<slug>.md` + GitHub Issue `idea`):** Bite-sized (1-PR) improvements, refactors, performance wins, and cross-repo borrows governed by [OPTIMIZE.md](../OPTIMIZE.md). Preserves `weak-evidence` and `rejected` outcomes in Git so workers never repeat dead ends.
- **Multi-slice executable specifications (`docs/specs/`):**
  - `docs/specs/proposed/YYYY-MM-DD-<slug>.md` — **Unapproved proposals** (e.g., Tier-4 ideation or major multi-PR shifts). Workers **never** implement `proposed/` specs until approved in Hermes Desktop, which moves the spec to `docs/specs/active/`.
  - `docs/specs/active/<slug>.md` — **Approved specs** actively decomposed into orthogonal Aurora Kanban cards.
  - `docs/specs/implemented/<slug>.md` — **Verified & landed specs** moved here once a Blind-First Judge confirms all acceptance criteria hold on `main`.

---

## 2. How to Write an Optimizable Spec (5 Required Sections)

Every spec in `docs/specs/{proposed,active}/` **must** be written as a black-box contract so a **Blind-First Judge** can test an implementation *before* reading the worker's diff or unit tests:

1. **`## 1. Problem & Measurable Target`**
   - State the concrete defect, latency/footprint metric, or protocol/runtime capability being added, and the measurable before/after bar. Avoid vague prose ("clean up X", "harden Y").
2. **`## 2. Black-Box Behavioral Contract & Edge Cases`**
   - Exact wire frames, Wasm host/guest calls, CLI/SDK signatures, state-hash/determinism invariants, refusal/error behavior, and explicit **Non-Goals**.
   - Never define expected behavior by referencing internal helper names or implementation structure.
3. **`## 3. Executable Acceptance / Blind-Check Command`**
   - Exact shell command(s) (e.g., `conformance/run ...`, `cargo test --locked -p ...`, `uv run --locked pytest ...`, `swift test --package-path ...`) that exit `0` iff the contract holds on a clean checkout.
4. **`## 4. Subsystem Touch-Set`**
   - Name the subsystem(s) from [`.repopt/repo-loop.yaml`](repo-loop.yaml) (`rust_runtime`, `wasm_guests`, `conformance`, `python_sdk_sim`, `go_sdk`, `apple_swift`, `spec_docs`) and note whether any shared root file (`Cargo.toml`, `.github/workflows/`, `conformance/` layout) requires Ground Rule 7 coordination.
5. **`## 5. Decomposition Slices`**
   - 1 to $N$ small, independently verifiable PR slices with shallow dependencies so parallel workers do not collide in the `main` merge queue.

---

## 3. Three-Altitude Git Memory (`.repopt/notes/`)

Durable operational knowledge lives in Git rather than dying inside closed Kanban card threads:

- **[`.repopt/notes/project.md`](notes/project.md)** — Repo-wide architecture boundaries, normative `spec/` precedence, crate layering (`scripts/check_structure.py`), disposable Cargo profile rules, and verified build/test invocations.
- **[`.repopt/notes/worker.md`](notes/worker.md)** — Implementation craft for `coglet` workers (Ground Rules 4 & 7, staying inside one subsystem, avoiding trailing ledger commits, private target dir cleanup).
- **[`.repopt/notes/judge.md`](notes/judge.md)** — Blind-first conformance verification, mock/real parity checks, fake-win traps, and merge-queue discipline (`gh pr merge <n>`).

**Maintenance rule:** Whenever a change alters a repo invariant, test invocation, or crate boundary, update the corresponding `.repopt/notes/*.md` file **in the same commit/PR**, and prune stale entries so each note file stays under `4,000` tokens (`repopt doctor` enforces this cap).

---

## 4. Escalation & Working-Session Handoff

- **Routine blockers** block on `clear_authority = "owning_session"` so `project_inbox_coglet` triages them first without interrupting David.
- **Merged spec alignment:** When a merged normative spec or ADR on `main` supersedes an older card's protocol/security detail by tightening isolation or aligning with the current supported contract (without adding spend, weakening CI, or dropping user-facing deliverables), follow `main` by default and document the alignment in the PR body and card comment.
- **Human decisions & approvals** (weakening security, changing user-facing scope, adding spend, or breaking a frozen contract via a new ADR) require a full structured brief (`situation`, `tried`, `why_human`, and concrete `choices` with `consequence`).
