---
id: mcpfs-catalog-budget-and-skill-ingest
kind: spec
status: active
issue: 513
created: 2026-12-06
origin: human:david
subsystems: [skills, rust_core]
critic_verdict: approve
decision: approve_build
decided_by: david
estimate:
  slices: 2
  cost_p50_usd: 5.5
  cost_p90_usd: 12.0
  wall_minutes_p50: 40
  wall_minutes_p90: 85
---

# Bounded MCP Catalog Ingestion & Digest-Verified MCP Skills `manage.patch` Bridge

- **Idea doc:** [docs/ideas/mcpfs-catalog-budget-and-skill-ingest.md](../../ideas/mcpfs-catalog-budget-and-skill-ingest.md)
- **Source inspiration:** [`openai/mcpfs`](https://github.com/openai/mcpfs) (`vfs/src/catalog_budget.rs`, `vfs/src/tool/help.rs`, `vfs/src/mcp.rs`, `vfs/src/tree.rs`)
- **Related contracts:** [ADR-0031](../../adr/0031-manage-port-and-filesystem-patches.md), [ADR-0049](../../adr/0049-softmax-mac-companion-adapters.md), [spec/capabilities/browser-mcp-macos.md](../../../spec/capabilities/browser-mcp-macos.md)

## 1. Problem & Measurable Target

Coglet intentionally keeps Wasm `handle()` steps deterministic and air-gapped (using `SoftmaxMCPHost` with `schema_sha256`-pinned manifests rather than mounting live FUSE/`ioctl` filesystems inside guests). However, two host/factory ingestion surfaces lack `openai/mcpfs`'s defensive resource accounting and MCP Skills ecosystem bridge:

1. **Unbounded MCP catalog & recursive `$ref` schema work:** Paginating `mcp.catalog` / `tools/list` / `resources/list` from an adversarial or bloated MCP server—or walking diamond/cyclic `$defs` + `allOf`/`anyOf`/`oneOf` JSON Schemas in `skills/macos-mcp/_toolbox.mjs` and host catalog verifiers—can exhaust memory or spin CPU before pin validation completes.
2. **No deterministic `io.modelcontextprotocol/skills` -> `manage.patch` bridge:** External MCP servers increasingly publish skill packs via the MCP Skills extension (`skills/list` + `resources/directory/read` with `sha256:` and `size` manifests), while Coglets receive skills exclusively between steps as signed `manage.patch` updates under `/code/skills/`.

**Measurable target:**
- Pre-allocation `CatalogBudget` (charging decoded JSON structure, string capacities, pagination cursors, and projected path nodes up to configurable caps, default `64 MiB` / `262,144` nodes) and a `$ref`/`allOf`/`anyOf`/`oneOf` `Work` visit budget (default `4,096` steps, max depth `64`) enforce deterministic fail-closed refusal in `skills/macos-mcp/` and Rust MCP catalog/URI helpers.
- New Rust helper module in `coglet-fs` (or `coglet-cli` / `coglet-runtime` skill-ingest module) validates `io.modelcontextprotocol/skills` manifests (`SKILL.md` entry requirement, skill-root prefix confinement, exact `sha256:<hex>` and byte `size` verification, conflicting-manifest refusal), maps external URIs losslessly via `uri_path()` (`~value`, `~empty`, `~opaque`, `~suffix`, `~sha256-`), and emits a deterministic `manage.patch` targeting `/code/skills/<slug>/...` with zero live runtime network dependencies.

## 2. Black-Box Behavioral Contract & Edge Cases

### A. Pre-Allocation `CatalogBudget` & Schema `Work` Limiter (`skills/macos-mcp/`)
1. `CatalogBudget` reserves byte and node allowance **before** retaining decoded catalog pages or pagination cursors (accounting for cursor retention across pages); failed reservations leave remaining budget intact and return `resource_exhausted` / refusal without partial mutation.
2. JSON Schema walker in `skills/macos-mcp/_toolbox.mjs` charges one `Work` unit per visited schema node, `$defs` pointer dereference, and `allOf`/`anyOf`/`oneOf`/`enum` branch; diamond-shared `$defs` explosions and cyclic `$ref`s deterministically refuse once the work or depth budget (`64`) is exhausted.
3. Never trusts MCP server `readOnlyHint` / `destructiveHint` annotations; `schema_sha256` pin mismatch continues to fail closed (`permission_denied`).

### B. Lossless `uri_path` & `io.modelcontextprotocol/skills` -> `manage.patch` Builder (`crates/coglet-fs/`)
1. `uri_path(uri: &str)` preserves scheme, authority, empty segments (`~empty`), non-hierarchical opaque URIs (`~opaque`), query/fragment suffixes (`~suffix`), parent/file collisions (`~value` when both `foo://a/b` and `foo://a/b/c` exist), percent-encodes unsafe/tilde/dot segments, and hashes components `> 255` bytes or paths `> 3,000` bytes with `~sha256-<hex>` / `~uri-<hex>`.
2. `verify_and_stage_mcp_skill(manifest, fetched_files, base_tree)` enforces:
   - Entry URI ends in `/SKILL.md` and appears in static `resources` manifests.
   - Every file URI starts with the skill root prefix (`<root>/`) and maps strictly under `/code/skills/<skill_slug>/` (passing `coglet_fs::validate_path`, forbidding `.git`, `..`, control bytes, or sibling-skill escapes).
   - Every fetched payload's byte length and `sha256:<hex>` digest match the manifest; duplicate URI declarations with conflicting digests/sizes fail closed.
   - Emits deterministic sorted `FileChange` entries ready for signed `manage.patch` application without altering `/data` or `/logs`.

### C. Non-Goals
- Do NOT mount live FUSE or `virtio-fs` filesystems inside Wasm coglets or perform network RPCs inside `handle()`.
- Do NOT change frozen `spec-v0` wire schemas (`abi.md`, `conventions.md`, `surface-protocol.md`).

## 3. Executable Acceptance / Blind-Check Command

```sh
node --test skills/macos-mcp/tests/*.test.mjs && cargo test --locked -p coglet-fs && python3 scripts/check_structure.py
```

## 4. Subsystem Touch-Set

- `skills` (`skills/macos-mcp/_toolbox.mjs`, `skills/macos-mcp/runner.mjs`, `skills/macos-mcp/tests/`)
- `rust_core` (`crates/coglet-fs/src/`)

## 5. Decomposition Slices

| Slice | Title | Subsystems | Depends on | Done When |
| --- | --- | --- | --- | --- |
| 1 | Add pre-allocation `CatalogBudget` and `$ref`/`allOf`/`anyOf` `Work` limiter to `skills/macos-mcp` with adversarial pagination and diamond-ref tests | `skills` | none | `node --test skills/macos-mcp/tests/*.test.mjs` passes budget exhaustion, cursor accounting, cyclic/diamond `$defs` refusal, and unchanged `schema_sha256` pin checks |
| 2 | Add lossless `uri_path` encoder and `io.modelcontextprotocol/skills` digest-verified `/code/skills/` patch builder in `coglet-fs` | `rust_core` | none | `cargo test --locked -p coglet-fs` passes URI collision/overlong hashing (`~value`, `~opaque`, `~suffix`, `~sha256-`), skill root confinement, `sha256`/size mismatch refusal, and deterministic tree-hash staging |
