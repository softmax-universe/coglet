---
status: shipped
priority: medium
issue: 330
source: softmax-universe/aide-harness
created: 2026-12-02
---

# WAL-Safe Live Hub State Export & Local Replica

- **Tracking issue:** [#330](https://github.com/softmax-universe/coglet/issues/330)
- **Reference repos:** `softmax-universe/aide-harness` (`export.js`, `fetch-workspace.js`)

## Problem / Motivation

Debugging a live Coglet hub or reproducing an incident currently requires ad-hoc copying of databases and state files, risking torn SQLite reads, write-lock stalls, or accidental leakage of auth tokens and credentials.

## Reference Implementation (`aide-harness`)

- **`export.js`:**
  - Runs SQLite in WAL mode and spawns a separate child process to run `VACUUM INTO <stage>/aide.sqlite` so live message routing and writes are never blocked.
  - Streams a `zstd`-compressed `tar` archive with strict anchored exclusions for secrets (`auth.json`, `mcp-auth.json`, `agent-token`, `.softmax`, bootstrap credentials, WAL/SHM sidecars).
  - Embeds a `MANIFEST.json` recording `workspace_id`, `export_id`, timestamp, active/working agents, and the exact exclusion list.
- **`fetch-workspace.js`:** Downloads an export archive and unpacks it into a runnable local replica directory.

## Proposed Design

1. **`coglet hub export`:** Add a non-blocking snapshot command using SQLite `VACUUM INTO` (with WAL mode enforced) + streaming `zstd` archive + `MANIFEST.json` metadata.
2. **Deny-by-default secret exclusions:** Centralize secret/credential path exclusions in one tested allow/deny list (device private keys, bootstrap tokens, provider auth files) and verify with an automated test that exported archives never contain secret material.
3. **`coglet hub replica <archive>`:** Unpack an export into an isolated local directory wired to mock/offline provider boundaries so engineers and worker agents can inspect or replay live hub state safely.

## Evidence & Outcome

Implemented by `crates/coglet-cli/src/hub_export.rs` and the CLI commands in
`crates/coglet-cli/src/main.rs`. The black-box suite
`crates/coglet-cli/tests/hub_export.rs` covers active-writer snapshots, secret
exclusions, offline inspect/replay, compressed/plain equivalence and malformed
archive cleanup. Replicas remain offline; unknown/private database schemas are
refused rather than certified safe to disclose. The shipped archive uses a
framed format (optionally zstd), not the originally suggested tar container.

## Acceptance Criteria

- [x] Exporting a hub under active write load completes without blocking writes or producing a corrupt SQLite file.
- [x] Secret-exclusion tests assert that device keys, tokens, and auth files are absent from the archive and listed in `MANIFEST.json`.
- [x] An offline local replica passes `coglet inspect` / native replay checks; it is never activated.

## Shipped compression (#330)

`coglet hub export --config CONFIG --output NEW_ARCHIVE` remains plain by default.
Use `--zstd` to stream the exact same inner framed format through one zstd frame
with a checksum; this is not tar. `coglet hub replica ARCHIVE --root NEW_ROOT`
auto-detects that wrapper without relying on a filename extension. Archive digest
and byte count describe the published outer bytes; manifest/file digests continue
to describe the inner logical contents. No RPC, grant, ABI or disclosure change.

Compressed replicas have fixed 8 GiB input and decoded-stream ceilings and a
64 MiB decoder window ceiling, independent of manifest claims. Truncation,
trailing data/frames (including empty or skippable frames), invalid checksums and
limit/size overflow fail with root cleanup. Publication remains atomic and
no-clobber; WAL eligibility, schema refusals and secret exclusions apply equally
to both encodings. Unknown database content is not certified public.

Named acceptance tests in `crates/coglet-cli/tests/hub_export.rs`:
`compressed_export_roundtrips_offline`,
`compressed_and_plain_exports_have_identical_logical_contents`,
`truncated_compressed_replica_cleans_root`,
`compressed_export_preserves_secret_exclusions`, and the mixed plain/compressed
active-writer snapshot/replay test. Decoder unit tests exercise fixed byte/window
ceilings and checked manifest totals.
