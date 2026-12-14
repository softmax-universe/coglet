# Scoped memory composed gate (synthetic, non-production)

This document describes the retained test-only compiled-guest fixture, not the
new [production metadata slice](memory-boundary.md). That slice separately wires
authenticated local configuration and public Store APIs, but does not yet wire
compiled execution, runtime custody or external export. The limitations below
still apply to this fixture; none of its selectors are production-runner proof.

This bounded implementation exercises the sole hub Store and the real compiled
memory guest together. It does not enable a private route. The runner is compiled
only into hub unit tests: no DeviceHandler, network, provider, manage, status,
receipt or trace-export adapter is attached. Fixture actor provisioning is not
production administrator authentication. Production local operator integration
remains an explicit prerequisite, not a bool or an asserted owner label.

Design before implementation:

* The existing Store connection owns all memory source bindings, exact grants,
  permanent query intents, target-wide monotonic dependencies and runtime custody.
  IMMEDIATE transactions serialize independent connections. Immutable rows have
  UPDATE/DELETE/REPLACE fences; grants retain higher-generation tombstones.
* A caller-owned transaction Authority check intersects enrolled peer, exact
  actor/ticket scope and verified current signed delegation, without taking an
  Authority lock or opening another transaction. This is eligibility, not private
  audience authentication.
* Admission authorizes every retained dependency and records exact intent and
  original deadline before installing any seed/inbox bytes or stepping. No narrower
  result subset can reduce the union. A pending custody marker precedes runtime
  changes; missing or pending custody refuses restart. Post-step custody binds the
  full snapshot and journal chain, not just the guest's self-consistent file pair.
* Publication reopens an IMMEDIATE transaction, rechecks original intent pins,
  full union, current time and Authority, and resolves candidates against exact
  retained record revision/text. No external transport is supported.
* A fixture can suspend between compute and publication, demonstrably return
  Pending, revoke through an independently opened Store, then resume and refuse.
  A restored old snapshot/journal pair must disagree with current Store custody.

Tests are written first and the initial compile failure retained separately.
Named equivalents use the `scoped_memory::tests::memory_` prefix. No production
privacy, whole-Store rollback resistance, process crash durability or supported
receiver qualification is inferred from this finite synthetic gate.

## Executable slice and limits

Select explicitly with `cargo test -p coglet-hub --lib scoped_memory -- --ignored`;
it is `cfg(test)` and Unix-only and requires `COGLET_MEMORY_WASM`. Default tests do not require an external Wasm artifact.
The fixture itself adds only the transaction-bound Authority eligibility seam;
it does not consume the separate production memory APIs or operator configuration.

The fixture stores exact runtime snapshot plus journal bytes in `kernel.db`, binds
those bytes to the independently retained dependency set, closes/reopens Store,
and deserializes the actual Runtime before a subsequent compiled guest step.
Every computed trace is independently re-executed with a separate NativeEngine.
Consistent old Runtime/snapshot/journal restoration, initial-state restoration,
pending custody and missing custody all deny before another step. This is not
RuntimeService WAL recovery, SIGKILL recovery or rollback resistance when an
attacker also rolls back the sole Store itself.

The selected fixture is deliberately bounded further: one record per provisioned
source on initial install; no subsequent corpus installation or code cut; local
creates only (no qualified update/revision workflow); fixture SQL grant/time
values are checked u32, while signed Authority generations remain unchanged u64.
Actor identities and approvals are test provisioning, not authenticated operator
requests. No claim covers administrator auth, remote writes, owner transfers,
malicious modified guests, general record visibility timing, streamed output,
real provider/cache/manage/debug/trace adapters or error sanitization on those
adapters. `export()` always refuses, but its tests do not qualify existing
DeviceHandler or manage-port (ADR-0031) paths. Never mount private data into those paths.
The local-summary regression is explicitly NOT the original malicious-guest
candidate/summary-laundering acceptance selector.

Reproduction from the repository root (existing qualified artifact is reused,
not rebuilt or relabeled):

```sh
export CARGO_TARGET_DIR=/home/ubuntu/.hermes/kanban/workspaces/t_01a2227414d94696/m1b2-scoped-target
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export COGLET_MEMORY_WASM=/home/ubuntu/.hermes/kanban/workspaces/t_01a2227414d94696/memory-guest-repair-target/wasm32-wasip1/release/coglet_memory_guest.wasm
cargo test --offline --locked -j2 -p coglet-hub --lib scoped_memory -- --ignored --nocapture
cargo test --offline --locked -j2 -p coglet-proto --lib
cargo test --test integration --offline --locked -j2 -p coglet-proto    -- authority:: scoped_authority:: delegation::
cargo clippy --offline --locked -j2 -p coglet-hub -p coglet-proto --all-targets -- -D warnings
cargo fmt -p coglet-hub -p coglet-proto --check
```

Artifact SHA-256:
`1a3c64f9c93dde10a88ff3385070dd21a80ff7b751497854105fbc5ec02b72b8`.
The fixture pins the exact digest and refuses missing/changed artifacts. The
build provenance inside the runtime fixture remains synthetic, not authenticated
build or product/M0c provenance. No Baby Bear guest or product pin changes.
