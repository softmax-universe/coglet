---
id: mcpfs-catalog-budget-and-skill-ingest
kind: spec
status: shipped
issue: 513
created: 2026-12-06
origin: human:david
subsystems: [skills, rust_runtime]
critic_verdict: approve
decision: approve_build
decided_by: david
estimate:
  slices: 2
  cost_usd_p50: 5.5
  cost_usd_p90: 12.0
  wall_minutes_p50: 40
  wall_minutes_p90: 85
---

# Bounded MCP Catalog Ingestion & Digest-Verified MCP Skills `manage.patch` Bridge

- **Idea doc:** [docs/ideas/mcpfs-catalog-budget-and-skill-ingest.md](../../ideas/mcpfs-catalog-budget-and-skill-ingest.md)
- **Source inspiration:** [`openai/mcpfs`](https://github.com/openai/mcpfs) (`vfs/src/catalog_budget.rs`, `vfs/src/tool/help.rs`, `vfs/src/mcp.rs`, `vfs/src/tree.rs`)
- **Related contracts:** [ADR-0031](../../adr/0031-manage-port-and-filesystem-patches.md), [ADR-0035](../../adr/0035-state-hash-git-tree-id.md), [ADR-0049](../../adr/0049-softmax-mac-companion-adapters.md), [spec/hub-protocol.md](../../../spec/hub-protocol.md), [spec/capabilities/browser-mcp-macos.md](../../../spec/capabilities/browser-mcp-macos.md)

## 1. Problem & Measurable Target

Coglet intentionally keeps Wasm `handle()` steps deterministic and air-gapped (using `SoftmaxMCPHost` with `schema_sha256`-pinned manifests rather than mounting live FUSE/`ioctl` filesystems inside guests). However, two host/factory ingestion surfaces lack `openai/mcpfs`'s defensive resource accounting and MCP Skills ecosystem bridge:

1. **Unbounded MCP catalog & recursive `$ref` schema work:** Paginating `mcp.catalog` / `tools/list` / `resources/list` from an adversarial or bloated MCP server—or walking diamond/cyclic `$defs` + `allOf`/`anyOf`/`oneOf` JSON Schemas in `skills/macos-mcp/_toolbox.mjs`—can exhaust memory or spin CPU before pin validation completes.
2. **No deterministic `io.modelcontextprotocol/skills` -> `manage.patch` bridge:** External MCP servers increasingly publish skill packs via the MCP Skills extension (`skills/list` + `resources/directory/read` with `sha256:` and `size` manifests), while Coglets receive skills exclusively between steps as signed `manage.patch` updates under relative `manage-code-path` paths (`skills/<skill_slug>/...` beneath `/code`).

**Measurable target:**
- Pre-allocation `CatalogBudget` (charging decoded JSON structure, string capacities, pagination cursors, and projected path nodes up to configurable caps, default `64 MiB` / `262,144` nodes) and a `$ref`/`allOf`/`anyOf`/`oneOf` `Work` visit budget (default `4,096` steps, max depth `64`) enforce deterministic fail-closed refusal in `skills/macos-mcp/`.
- New Rust module in `crates/coglet-proto` (alongside `manage_patch.rs`) validates `io.modelcontextprotocol/skills` manifests (`SKILL.md` entry requirement, skill-root prefix confinement, exact `sha256:<hex>` and byte `size` verification, conflicting-manifest refusal), encodes skill resource paths losslessly into `manage-code-path`-compliant relative paths (`skills/<skill_slug>/...` using `[a-zA-Z0-9_.-]`-only characters, `1..=128` bytes/segment, `1..=32` segments), and builds deterministic sorted `FileChange` entries (`<= 4,096` files, lowercase-hex `bytes`) + `/code` `code_tree_hash` revisions ready for signed `manage.patch` signing and `Patch::prepare` validation.

## 2. Black-Box Behavioral Contract & Edge Cases

### A. Pre-Allocation `CatalogBudget` & Schema `Work` Limiter (`skills/macos-mcp/`)
1. `CatalogBudget` reserves byte and node allowance **before** retaining decoded catalog pages or pagination cursors (accounting for cursor retention across pages); failed reservations leave remaining budget intact and return `resource_exhausted` / refusal without partial mutation.
2. JSON Schema walker in `skills/macos-mcp/_toolbox.mjs` charges one `Work` unit per visited schema node, `$defs` pointer dereference, and `allOf`/`anyOf`/`oneOf`/`enum` branch; diamond-shared `$defs` explosions and cyclic `$ref`s deterministically refuse once the work or depth budget (`64`) is exhausted.
3. Never trusts MCP server `readOnlyHint` / `destructiveHint` annotations; `schema_sha256` pin mismatch continues to fail closed (`permission_denied`).

### B. `manage-code-path`-Safe URI/Skill Projection & `manage.patch` Stager (`crates/coglet-proto/`)
1. Adapts `mcpfs`'s collision-free path projection strictly to frozen `manage-code-path` rules (`^[a-zA-Z0-9_.-]+(/[a-zA-Z0-9_.-]+)*$`, `1..=32` segments, `1..=128` bytes/segment, forbidding `.`, `..`, case-insensitive `.git`, `~`, `%`, and leading `/`):
   - Preserves clean ASCII `[a-zA-Z0-9_-]` and interior/non-reserved `.` verbatim (`SKILL.md`, `references/guide.txt`).
   - Escapes reserved sentinels and non-`[a-zA-Z0-9_.-]` bytes using `[a-zA-Z0-9_.-]`-only `_x<2-lower-hex>` escapes and `._` sentinels (`._value` when a URI is both a resource and a parent prefix, `._empty`, `._opaque`, `._suffix.`, and `._sha256-<64-lower-hex>` when an encoded segment exceeds `128` bytes or depth exceeds `32` segments), guaranteeing a deterministic collision-free mapping that passes `manage_patch::Patch::prepare`.
2. `stage_mcp_skill_patch(manifest, fetched_files, current_code_files, generation)` enforces:
   - Entry URI ends in `/SKILL.md` and is present in static `resources` manifests.
   - Every file URI starts with the skill root prefix (`<root>/`) and maps strictly under relative `skills/<skill_slug>/...` (`1..=4,096` total `FileChange`s, no sibling-skill or root escapes).
   - Every fetched payload's byte length and `sha256:<hex>` digest match the manifest; duplicate URI declarations with conflicting digests/sizes fail closed.
   - Emits sorted unique `FileChange` entries (`path` relative to `/code`, lowercase-hex `bytes`) and computes `base` / `revision` via `manage_patch::code_tree_hash`, never touching `/data` or `/logs`.

### C. Non-Goals
- Do NOT mount live FUSE or `virtio-fs` filesystems inside Wasm coglets or perform network RPCs inside `handle()`.
- Do NOT alter frozen `spec-v0` wire schemas (`abi.md`, `conventions.md`, `surface-protocol.md`, `hub.cddl` `manage-code-path`).

## 3. Executable Acceptance / Blind-Check Command

```sh
node --test skills/macos-mcp/tests/*.test.mjs && cargo test --locked -p coglet-proto && python3 scripts/check_structure.py
```

## 4. Subsystem Touch-Set

- `skills` (`skills/macos-mcp/_toolbox.mjs`, `skills/macos-mcp/runner.mjs`, `skills/macos-mcp/tests/`)
- `rust_runtime` (`crates/coglet-proto/src/`)

## 5. Decomposition Slices

| Slice | Title | Subsystems | Depends on | Done When |
| --- | --- | --- | --- | --- |
| 1 | Add pre-allocation `CatalogBudget` and `$ref`/`allOf`/`anyOf` `Work` limiter to `skills/macos-mcp` with adversarial pagination and diamond-ref tests | `skills` | none | `node --test skills/macos-mcp/tests/*.test.mjs` passes budget exhaustion, cursor accounting, cyclic/diamond `$defs` refusal, and unchanged `schema_sha256` pin checks |
| 2 | Add `manage-code-path`-compliant URI/skill path encoder and `io.modelcontextprotocol/skills` digest-verified `manage.patch` builder in `coglet-proto` | `rust_runtime` | none | `cargo test --locked -p coglet-proto` passes collision/overlong hashing (`._value`, `._opaque`, `._suffix.`, `._sha256-`, `<= 128`-byte segments, `<= 32` depth), `sha256`/size mismatch refusal, and round-trip `Patch::prepare` + `code_tree_hash` verification |
