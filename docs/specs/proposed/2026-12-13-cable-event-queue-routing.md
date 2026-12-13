# Proposal: Cable Event Queue Routing, Hub Registration & Erlang-Style Mail Bindings

status: proposed
date: 2026-12-13

## 1. Problem & Measurable Target

Multi-worker Coglets need a clean runtime boundary separating **who supervises the Coglet** from **which thread currently handles incoming mail (`stdin`)**:

1. **Supervisor vs. workers:** A Coglet starts with one initial worker—the **supervisor**—to which the runtime pins the Coglet's out-of-band interrupt handle. Additional threads spun up on the Coglet's thread-runner capabilities are **workers**.
2. **Declarative cable routing (`stdin`) & local hub registration:** At startup `stdin` defaults to `* -> Supervisor`, but the supervisor must be able to declare to the runtime:
   - how the Coglet registers with its local router hub (`HubRegistration`: bound hub address, inbound `subscribes` patterns, and outbound `needs` / `owns` capabilities), and
   - how incoming mail on `stdin` is split or handed off across its workers (`CableRouteTable`: e.g. `system.*` to `Supervisor` and `metrics.*` to `Worker("metrics")`, or `*` handed completely to `Worker("main")` while keeping the runtime's interrupt port pinned to `Supervisor`).
3. **Zero-boilerplate Erlang-style deframing & framing:** Hand-writing repetitive JSON/CBOR map deframing on `Event` inputs and framing on `Action` / `Event` outputs drifts from the routing table. A single declarative `cable!` template should compile one Erlang-style destructuring/structuring specification into both the runtime `CableRouteTable` + `HubRegistration` and strongly-typed Rust handler traits, dispatchers, and outbound emitters.

**Measurable target:** `0` changes to frozen Wasm ABI 1.0 imports or `Cargo.lock`, `100%` parity between host-side `CableRouteTable` clause matching and guest-side `cable!` destructuring dispatch, and `< 1,500` total LOC across types, runtime, guest SDK, and tests.

## 2. Black-Box Behavioral Contract & Edge Cases

- **Shared routing & pattern model ([`crates/coglet-types/src/cable.rs`](../../../crates/coglet-types/src/cable.rs)):**
  - `MailTarget`: `Supervisor` or `Worker(id)` (`1..=64` ASCII `[A-Za-z0-9_-]`, up to `MAX_WORKERS = 16`).
  - `MailPattern`: ordered path segments (`Exact`, `_` `Ignore`, `{var: Type}` typed `Bind`, trailing `*` or `{*rest}`) plus payload field clauses (`_` presence check, literal constant guard, `{var: Type}` typed `Bind`). `/` and `.` act as equivalent path segment separators so `system.*` and `/system/*` match `common::event` `kind` values (`system.patch`) identically without allowing untrusted payload fields to spoof `event.kind`.
  - `CableRouteTable`: ordered first-match-wins rules (`1..=64`). `CableRouteTable::default_supervisor()` starts at `* -> Supervisor`; `CableRouteTable::handoff_all(worker)` routes `* -> Worker(worker)`.
  - `HubRegistration`: bounded `coglet_id`, `hub_address`, `subscribes`, `needs`, and `owns`, capped at `64 KiB` before JSON deserialization.
- **Runtime event queue coordinator ([`crates/coglet-runtime/src/event_queue.rs`](../../../crates/coglet-runtime/src/event_queue.rs)):**
  - `CogletEventQueue`: owns per-target bounded [`Router`](../../../crates/coglet-runtime/src/router.rs) queues (`Supervisor` + registered `Worker` slots), a bounded `stdout` outbox junction, and a dedicated `SupervisorInterrupt` queue pinned permanently to `MailTarget::Supervisor` even when `* -> Worker(...)` owns all `stdin` traffic.
  - **Fail-closed authority:** Only `MailTarget::Supervisor` may call `register_hub`, `register_worker`, `retire_worker`, or `set_routing_table` (or commit `/data/runtime/{hub-registration,cable-routes}.json` synced via `sync_from_supervisor_snapshot`). Worker attempts to mutate routing or hub registration fail with `permission_denied`.
  - **Fail-closed ingress/egress:** External ingress refuses reserved internal kinds (`runtime.*`, `action.outcome`, `llm.reply`) and unsubscribed kinds once `HubRegistration` is active; egress refuses foreign `coglet` IDs and undeclared capabilities.
- **Erlang-style guest template ([`sdk/guest-rust/macros/src/cable.rs`](../../../sdk/guest-rust/macros/src/cable.rs), [`sdk/guest-rust/src/cable.rs`](../../../sdk/guest-rust/src/cable.rs)):**
  - `coglet_guest_rust::cable! { pub mod M { hub { ... } routes { ... } out { ... } } }` generates `M::routing_table()`, `M::stage_routing_table(ctx)`, `M::hub_registration(id)`, `M::stage_hub_registration(ctx, id)`, `M::Inbound`, `M::destructure(&Event)`, `M::SupervisorHandler` + `M::dispatch_supervisor(...)`, per-worker `<Name>WorkerHandler` + `dispatch_<name>_worker(...)`, and typed structuring functions `frame_<fn>`, `event_<fn>`, and `emit_<fn>` (rejecting path-segment injection fail-closed).
- **Non-Goals:** Does not alter frozen `coglet_v0` Wasm imports (`timer`, `emit`, `llm`, `log`), frozen CDDL wire schemas under `spec/`, or `coglet-hub` iroh ALPN framing.

## 3. Executable Acceptance / Blind-Check Command

```sh
python3 scripts/check_structure.py && \
python3 scripts/ci/check_file_loc.py --base origin/main && \
cargo test --locked -p coglet-types --test cable && \
cargo test --locked -p coglet-runtime --test event_queue && \
cargo test --locked -p coglet-guest-rust --test cable
```

## 4. Subsystem Touch-Set

- `rust_runtime` (`crates/coglet-types/`, `crates/coglet-runtime/`)
- `wasm_guests` (`sdk/guest-rust/`, `sdk/guest-rust/macros/`)
- `spec_docs` (`docs/specs/proposed/2026-12-13-cable-event-queue-routing.md`)
- Shared root files (`Cargo.toml`, `Cargo.lock`, `.github/workflows/`, `conformance/`): **untouched**.

## 5. Decomposition Slices

1. **Single cohesive proposal PR (`<= 1,500` LOC):** Land `coglet_types::cable`, `coglet_runtime::event_queue`, `coglet_guest_rust::cable` + `cable!` proc-macro, and contract/integration tests across all three crates.
