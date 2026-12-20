# Lens: Repo Cleanup & Reliability (`coglet`)

Scan `crates/`, `sdk/`, `coglets/`, `conformance/`, `sim/`, `tools/`, `surfaces/`, and `apps/softmax-mac/` (staying scoped to a single subsystem from [`../repo-loop.yaml`](../repo-loop.yaml) per proposal) for bounded, measurable engineering wins:

- **Determinism, parity & boundary gaps:** Divergences between `coglet-mock`, `coglet-engine-wamr`, and `coglet-engine-wasmtime`; missing CBOR float/indefinite-length refusals; unguarded capability/grant checks; or unbounded timeouts/channels in router/adapter loops (`crates/coglet-hub/`, `crates/coglet-work/`).
- **Crate layering & dead shims:** Retired pre-[ADR-0020](../../docs/adr/0020-vocabulary.md) / pre-[ADR-0031](../../docs/adr/0031-manage-port-and-filesystem-patches.md) internal shims, duplicated codec/fixture helpers across SDKs, or tight couplings that can be simplified with net negative LOC while preserving `python3 scripts/check_structure.py`.
- **Quarantine burn-down & fast-check speed:** Root-causing quarantined flakes in `ci/quarantine.toml` (`python3 scripts/ci/quarantine.py check`) or speeding up slow subsystem `fast_check` tests without weakening coverage or altering `.cargo/config.toml` disposable profiles (`debug = 0`, `incremental = false`).

**Bar to propose:** Must name a concrete correctness/determinism hazard, quarantine removal, net complexity reduction, or measurable test/runtime speedup with an exact blind-check command. Skip cosmetic style nits.
