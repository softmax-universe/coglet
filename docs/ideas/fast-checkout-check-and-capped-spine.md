---
status: shipped
priority: medium
issue: 335
source: eshear/development-of-exceptions, eshear/theory-of-exceptions
created: 2026-12-02
---

# Sub-5s Checkout Health Check & Capped Architecture Spine

- **Tracking issue:** [#335](https://github.com/softmax-universe/coglet/issues/335)
- **Reference repos:** `eshear/development-of-exceptions` (`scripts/check_runtime.py`), `eshear/theory-of-exceptions` (`theory/master.md`)

## Problem / Motivation

Full Rust/WAMR/Swift builds take minutes and require heavy toolchains, so workers starting a fresh worktree often waste time compiling everything before verifying that the checkout, manifests, docs links, and ideas index are healthy. Meanwhile, sprawling docs make orientation expensive.

## Proposed Design

1. **Stdlib-only `< 5s` checkout check (`scripts/check_checkout.py`):** Verify repo invariants using only Python 3.12+ stdlib and Git (no Cargo, npm, or Swift invocation):
   - Validate `OPTIMIZE.md` and `docs/ideas/` frontmatter (`status`, `priority`, `issue`, `source`, `created`) and index table completeness.
   - Verify required workspace manifests and key design-doc links exist.
   - Exit non-zero with concise diagnostics on any drift.
2. **Capped architecture spine:** Maintain a single canonical spine doc (`<= 2,000` prose lines) with typed links into subsystem design docs, ADRs, and acceptance specs so any new worker orients in one read.

## Acceptance Criteria

- [ ] `python3 scripts/check_checkout.py` runs in `< 5s` on a clean checkout with zero third-party packages.
- [ ] CI `docs` job runs `check_checkout.py` to keep `docs/ideas/` frontmatter and index links valid.
- [ ] Architecture spine stays under the 2,000-line cap and links to all active subsystems.
## Evidence & Outcome

The checkout preflight shipped in [PR #518](https://github.com/softmax-universe/coglet/pull/518), and the bounded architecture spine in [PR #520](https://github.com/softmax-universe/coglet/pull/520). See [`scripts/check_checkout.py`](../../scripts/check_checkout.py) and [the spine](../cogent-design/README.md).
