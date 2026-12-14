---
status: shipped
priority: high
issue: 513
source: openai/mcpfs (vfs/src/catalog_budget.rs, vfs/src/tool/help.rs, vfs/src/mcp.rs, vfs/src/tree.rs)
created: 2026-12-06
---

# Pre-allocation MCP catalog budgets and digest-verified MCP Skills `manage.patch` ingestion

- **Tracking issue:** [#513](https://github.com/softmax-universe/coglet/issues/513)
- **Implemented spec:** [docs/specs/implemented/2026-12-06-mcpfs-catalog-budget-and-skill-ingest.md](../specs/implemented/2026-12-06-mcpfs-catalog-budget-and-skill-ingest.md)
- **Reference:** [`openai/mcpfs`](https://github.com/openai/mcpfs) (`vfs/src/catalog_budget.rs`, `vfs/src/tool/help.rs`, `vfs/src/mcp.rs`, `vfs/src/tree.rs`)

## Problem / Motivation

Coglet deliberately rejected live `/net/<adapter>` filesystem mounts ([Secrets and adapters](../cogent-design/secrets.md), [Build plan](../plan.md)) because synchronous mid-step FUSE/`ioctl` RPCs and TTL-mutating resource reads break deterministic WAMR `coglet replay`, and because [ADR-0049](../adr/0049-softmax-mac-companion-adapters.md)'s `SoftmaxMCPHost` (`schema_sha256` pins, `person`-confirmed writes, secret scrubbing) provides a stronger trust boundary than `mcpfs`.

However, `openai/mcpfs` solves two adjacent host/factory problems that Coglet's MCP and skill surfaces currently leave open:

1. **Adversarial MCP catalog pagination & `$ref` schema blowups:** Paginating `tools/list` or `resources/list` without charging decoded JSON heap + pagination cursors up front—or walking diamond/cyclic `$defs` + `allOf`/`anyOf`/`oneOf` JSON Schemas in [skills/macos-mcp](../../skills/macos-mcp/README.md)—lets a faulty or malicious MCP server exhaust memory or CPU before pin checks finish.
2. **Ecosystem MCP Skills (`io.modelcontextprotocol/skills`) ingestion:** MCP servers can advertise multi-file skill packs with `sha256:` digests and exact byte sizes, while Coglets accept skills strictly between steps as signed `manage.patch` updates under relative `skills/<slug>/...` `manage-code-path` paths ([ADR-0031](../adr/0031-manage-port-and-filesystem-patches.md), [spec/hub-protocol.md](../../spec/hub-protocol.md)).

## Proposed Design

1. **Pre-allocation `CatalogBudget` & Schema `Work` Limiter (`skills/macos-mcp/`):**
   - Charge decoded JSON structure, string capacities, retained pagination cursors, and projected path nodes against explicit caps before retaining each page; failed charges preserve remaining budget and refuse cleanly.
   - Bound JSON Schema validation/traversal in `skills/macos-mcp/_toolbox.mjs` with a cumulative `Work` counter (across `$defs` pointers and `allOf`/`anyOf`/`oneOf` branches) alongside depth cap `64`.
2. **`manage-code-path`-Compliant Skill Projection & `manage.patch` Stager (`crates/coglet-proto/`):**
   - Adapt `mcpfs`'s collision-free URI/path projection to frozen `manage-code-path` constraints (`^[a-zA-Z0-9_.-]+(/[a-zA-Z0-9_.-]+)*$`, `1..=32` segments, `1..=128` bytes/segment, `[a-zA-Z0-9_.-]`-only `_x<hex>` / `._value` / `._opaque` / `._suffix.` / `._sha256-` sentinels rather than `~` or `%`).
   - Verify `io.modelcontextprotocol/skills` manifests (`SKILL.md` entry, skill-root prefix confinement, exact `sha256:<hex>` and byte `size` match, conflicting-manifest refusal) and emit deterministic sorted relative `skills/<slug>/...` `FileChange`s (`<= 4,096` files, lowercase-hex `bytes`) + `/code` `code_tree_hash` revisions validated against `Patch::prepare`.

## What Not to Take / Non-Goals

- Mounting FUSE or `virtio-fs` inside Wasm coglets, or issuing synchronous `ioctl` tool calls inside `handle()`.
- Trusting MCP server `readOnlyHint` annotations or exposing unreviewed/unpinned tools without `SoftmaxMCPHost` manifest pins.
- Altering frozen `spec-v0` wire protocols (`manage-code-path`) or Wasm ABI host functions.

## Acceptance Criteria

- [ ] `node --test skills/macos-mcp/tests/*.test.mjs` covers pre-allocation catalog/cursor budget exhaustion and diamond/cyclic `$defs` `Work`-cap refusal while preserving `schema_sha256` pin checks.
- [ ] `cargo test --locked -p coglet-proto` covers `manage-code-path` collision/overlong encoding (`._value`, `._opaque`, `._suffix.`, `._sha256-`), skill-root confinement, `sha256`/size mismatch refusal, and `Patch::prepare` + `code_tree_hash` round-trip verification.
## Evidence & Outcome

Catalog budgets and skill staging shipped in [PR #526](https://github.com/softmax-universe/coglet/pull/526) and [PR #523](https://github.com/softmax-universe/coglet/pull/523), respectively; issue #513 is closed. See [`skills/macos-mcp/`](../../skills/macos-mcp/README.md) and [`crates/coglet-proto/`](../../crates/coglet-proto/README.md).
