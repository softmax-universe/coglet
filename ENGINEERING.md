# Engineering contract

The standing rules for changing this repository. Task plans apply them. Workflow
lives in [AGENTS.md](AGENTS.md).

## Enforcement layers, strongest first

1. **Closed Rust and Wasm ABI types.** The wrong thing cannot be written: closed
   enums and schemas, narrow APIs, crate layering.
2. **Automated conformance and codegen checks.** The wrong thing fails a test.
3. **Prose.** This file, ADRs and review. Move a recurring review comment into
   layer 1 or 2.

## Canonical contract surfaces

Extend these. Do not start a parallel contract directory.

- [`spec/`](spec/): frozen protocols, CDDL and JSON schemas, golden fixtures.
- [`conformance/`](conformance/README.md): black-box suites shared by real
  implementations and mocks.
- [`codegen/contracts.json`](codegen/contracts.json): the registry of generated
  and draft-validated contracts. `codegen/run --check` rejects stale output.
- [`codegen/cross_check.py`](codegen/cross_check.py): checks generated validators
  against independently executed schemas.
- [`docs/adr/`](docs/adr/README.md): decisions that break a frozen wire protocol,
  Wasm ABI or security/privacy boundary.

## Rules

- **A refactor preserves observable behavior.** A missing test does not show that
  a behavior is unwanted. Removing one is a behavior change and is labelled so.
- **One owner per decision.** Adapters supply facts and isolate OS capabilities;
  they do not add a second policy.
- **Distinct outcomes stay distinct.** Failure, refusal, uncertainty and silence
  are not collapsed into a boolean, `None` or a timeout.
- **Optional work does not stall or rewrite the live path.** A diagnostic,
  journal or cleanup seam on a liveness-critical adapter needs a fault-injection
  test, with raising work and, where it can block, held work. A record that is
  required for safety is not optional and fails closed.
- **Completeness claims enumerate the real registry** (methods, event kinds,
  error variants). Fixtures alone do not show that nothing is missing.
- **Use the simplest mechanism.** Do not add an owner, lease, retry queue or
  background worker for an edge case.

## Where checks run

- `conformance.yml`: `codegen/run --check` and the harness tests in
  `conformance/tests`, within its 60s budget.
- `rust.yml`: a small core subset of Rust tests.
- `conformance-deep.yml` (on demand) and `rust-deep.yml` (on demand, and daily
  on `main` from `rust-deep-daily.yml`): `cross_check.py`, registered suites and
  workspace tests. A green PR check does not imply these
  ran; see [local verification](AGENTS.md#local-verification).
