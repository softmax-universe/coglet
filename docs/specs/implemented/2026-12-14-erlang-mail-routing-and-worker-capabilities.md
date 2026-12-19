---
id: erlang-mail-routing-and-worker-capabilities
kind: spec
status: implemented
created: 2026-12-14
origin: human:emmett
subsystems: [rust_runtime]
requires_human_choice: true
---

# Erlang Destructuring Mail Routing & External Worker Capabilities (`hub.routing`)

- **Related contracts:** [ADR-0020](../../adr/0020-vocabulary.md), [ADR-0036](../../adr/0036-distributed-cogent-and-presence.md), [ADR-0038](../../adr/0038-private-observation-ownership.md), [ADR-0045](../../adr/0045-presence-attention-router-wire.md), [ADR-0047](../../adr/0047-local-operator-manage-observations.md), [spec/conventions.md](../../../spec/conventions.md), [spec/hub-protocol.md](../../../spec/hub-protocol.md)

## 1. Problem & Measurable Target

A supervisor Coglet (`cogletd`) currently holds a fixed `Registration.events` subscription set on `coglet-hub` and a single flat FIFO `Router` queue in `coglet-runtime`. When a Coglet manages multiple local worker loops—or owns an external worker Coglet (`coglet:<64-hex>`) granted to it on the same Hub—there is no shared runtime routing table to split incoming subscribed mail across workers without relaying every event through the supervisor's guest step loop.

**Measurable target:**
- Introduce one shared, runtime-parsed Erlang `receive ... end` destructuring / `stdout ! {...}` structuring DSL (`coglet-types`) used identically inside `coglet-runtime` (`CogletMailRouter` + `Router::drain_into_mail_router`) and across `coglet-hub` (`HubWorkerCapability` + CAS-fenced `hub.routing` `replace` / git-style unified `diff` updates).
- Zero-hop Hub splitting diverts matching public events directly into granted external worker queues during `hub.events` admission (`O(1)` hoisted table load per batch) while keeping `Registration.events` fixed, enforcing strict 1-level exclusive worker ownership, hard-blocking all 10 reserved control/private-store domains, and falling back to the supervisor with **zero cursor wedging** whenever an external worker stalls (`256` pending), expires, or is revoked.

## 2. Black-Box Behavioral Contract & Edge Cases

### A. Erlang Routing DSL, Structuring & CAS Unified Diffs (`crates/coglet-types/`)
1. **Inbound `ErlangMailTable` (`receive ... end`):** `1..=64` ordered clauses, `<= 16` tuple segments, `<= 32` map keys, `MAX_NEST_DEPTH = 16`, `<= 64 KiB` source. Event `kind` splits on `.` / `/`: `lowercase` atoms (excluding `true`/`false`) and non-`./` quoted strings match exact segments; `Capitalized` variables bind with optional `: str | u64 | i64 | bool | map | list | any` guards (enforcing repeated-variable equality); `_` ignores one segment; trailing `*` matches `>= 0` segments; final `#{k := Pat}` destructures `payload`. Targets are `self` or `worker("...")` (optional `! Msg` / `! _`). `parse(to_canonical_erlang()) == self` holds for all valid/deserialized tables (`#[serde(try_from = ..., deny_unknown_fields)]`), and `revision_sha256()` hashes canonical UTF-8 bytes.
2. **Outbound `ErlangSendTemplate` (`[Chan !] {seg1, seg2, #{k => Expr}}`):** Validates structured `kind` against `"capability-name"` and checks CBOR profile depth at `depth = 1` (`payload` values at `depth >= 2`) so constructed `Event`/`Action` envelopes never overflow `MAX_DEPTH`.
3. **CAS `RoutingUpdate` (`replace` xor `diff`):** Closed `hub.routing` `args` require 64-hex `base_revision` and strictly `"source"` xor `"diff"`. `apply_unified_diff` accepts single-file `git diff -U0` hunks with strict per-line count bounds; `unified_diff` strips common prefix/suffix in `O(n + m)` and caps 2D LCS DP at `16,384` cells (linear fallback above cap).

### B. Internal Runtime Mail Router & 1-Hop Worker Sub-Tables (`crates/coglet-runtime/`)
1. `Router::drain_into_mail_router(&mut mail_router, max_events)` converts queued JSON events via deterministic CBOR (`Event::from_cbor`) and routes into bounded (`256`) local mailboxes without losing events when a target mailbox is full; `consume_local` drains processed prefixes.
2. `WorkerSelfRoutePolicy { delegable_workers }` grants a local worker `w` its own isolated `worker_subtables[w]` evaluated for **at most one hop** on mail already routed to `w` by `supervisor_table` (preventing worker clause shadowing, `MAX_CLAUSES` exhaustion, and `A -> B -> A` loops).
3. `stage_hub_routing_{replace,diff}` validates external worker clauses against local `ExternalWorkerCapability` grants, rejects concurrent unacknowledged staging, and advances `hub_table_shadow` only on `ack_hub_routing` (scrubbing `hub_table_shadow` in lockstep on capability narrowing/revocation).

### C. Hub External Worker Capabilities & Zero-Hop Mail Splitting (`crates/coglet-hub/`)
1. **`HubWorkerCapability { supervisor, worker, generation, allowed_prefixes }`:** Provisioned via `local-1` operator `Service` (`worker.capability.{grant,revoke}`, requiring explicit `hub.events` grant policy on both targets) or `Kernel::{grant,revoke}_worker_capability`. Enforces `UNIQUE(worker)`, 1-level tree exclusivity (`supervisor` cannot be a worker; `worker` cannot be a supervisor), monotonic `generation > old`, registration in `registry`, and same-cogent membership whenever `presence_state`/`presence_members` is active.
2. **Reserved non-divertible domains:** `speech`, `runtime`, `action` (including `action.outcome`), `mail`, `health`, `location`, `person`, `media`, `people`, `messaging`, and any `private-ownership-foundation` overlay row can never be granted or diverted.
3. **`Kernel::apply_hub_routing(peer, action, context, runtime_clock)`:** Enforces hosted-source self-binding (`context.actor == supervisor`), non-ended ticket, `Registration.actions` `"hub.routing"` grant, `Authority::authorize_scope` on `"hub.events"` against the Hub's **Unix clock**, and `action.deadline` against the separate **`runtime_clock`** (supervisor logical µs). Deduplicates `(supervisor, action_id)` via bounded (`<= 256`) scope-bound `hub_mail_route_ops` receipts and terminal failure tombstones.
4. **Non-wedging admission & independent watermarks:** Diverted sequences track `(worker, source) -> seq` in `diverted_watermarks` (never advancing or wedging `worker`'s direct `watermarks` row). If a worker's queue is full (`256`), watermark conflicts, cogent membership diverges, or worker peer/grant/delegation expires or is revoked (`Kernel::revoke_peer` and `grant.revoke` atomically purge `worker_capabilities` and scrub `hub_mail_routes` clauses to `self`), delivery audits the fallback and lands on `supervisor` without wedging `cursors`.

### D. Human Design Fork & Non-Goals
- **Non-Goals (this spec):** Frozen QUIC ALPN methods in `spec/hub-protocol.md` and `coglet-proto` remain unchanged (`Kernel::apply_hub_routing` is a trusted local runtime-adapter API).
- **Follow-up fork (`requires_human_choice`):** Decide after reviewing these 5 slices whether remote Coglets should also update `hub.routing` directly over QUIC (via a follow-up ADR + `spec/messages/hub.cddl` + `conformance/` vector) and how guest Wasm exposes local/Hub routing calls (`sdk/guest-rust` hostcall vs. `/routing` filesystem interface).

## 3. Executable Acceptance / Blind-Check Command

```sh
cargo test --locked -p coglet-types --test mail_routing && \
cargo test --locked -p coglet-runtime --test mail_routing && \
cargo test --locked -p coglet-hub --test external_worker_routing && \
cargo test --locked -p coglet-hub --features private-ownership-foundation --test external_worker_routing && \
cargo clippy --locked -p coglet-types -p coglet-runtime -p coglet-hub --lib --test mail_routing --test external_worker_routing -- -D warnings && \
python3 scripts/check_structure.py && \
python3 scripts/ci/check_file_loc.py --base origin/main
```

## 4. Subsystem Touch-Set

- `rust_runtime` (`crates/coglet-types/`, `crates/coglet-runtime/`, `crates/coglet-hub/`, plus 2 workspace-internal `sha2`/`hex` dependency lines in `Cargo.lock`; zero root `Cargo.toml` or `spec/` edits)

## 5. Decomposition Slices

| Slice | Title | Subsystems | Depends on | Done When |
| --- | --- | --- | --- | --- |
| 1 | Add Erlang `receive ... end` AST, destructuring parser, canonicalizer & reserved-domain guards in `coglet-types` (`<= 1,200` LOC) | `rust_runtime` | none | `cargo test --locked -p coglet-types --test mail_routing` passes canonical round-trip, delimiter/depth limits, `deny_unknown_fields`, and reserved-domain checks |
| 2 | Add `ErlangSendTemplate` structuring, workspace `sha2` revisions & memory-bounded unified diffs in `coglet-types` (`<= 950` LOC) | `rust_runtime` | Slice 1 | `cargo test --locked -p coglet-types --test mail_routing` passes `capability-name` & depth-1 profile checks, `git diff -U0` hunk bounds, and `16,384`-cell DP fallback |
| 3 | Add `CogletMailRouter`, `Router::drain_into_mail_router`, 1-hop worker sub-tables & `hub.routing` staging in `coglet-runtime` (`<= 1,000` LOC) | `rust_runtime` | Slice 2 | `cargo test --locked -p coglet-runtime --test mail_routing` passes arrival drain, sub-table isolation/cycle safety, `consume_local`, and shadow sync |
| 4 | Add `Store` external worker capabilities, `diverted_watermarks` & non-wedging Hub mail splitting in `coglet-hub` (`<= 1,200` LOC) | `rust_runtime` | Slice 2 | `cargo test --locked -p coglet-hub --test external_worker_routing` passes `UNIQUE(worker)` 1-level tree exclusivity, `256`-full fallback, independent watermarks, and failure tombstones |
| 5 | Wire `Kernel::apply_hub_routing` scope/clock authority, `local-1` operator `worker.capability.{grant,revoke}` & `revoke_peer` failover in `coglet-hub` (`<= 800` LOC) | `rust_runtime` | Slices 3, 4 | Default and `--features private-ownership-foundation` `external_worker_routing` tests pass Unix-vs-logical clock separation, scope auth, `Service` admission, and `revoke_peer` worker reassignment |
