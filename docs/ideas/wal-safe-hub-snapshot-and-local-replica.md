---
status: idea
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

## Acceptance Criteria

- [ ] Exporting a hub under active write load completes without blocking writes or producing a corrupt SQLite file.
- [ ] Secret-exclusion tests assert that device keys, tokens, and auth files are absent from the archive and listed in `MANIFEST.json`.
- [ ] A local replica boots cleanly from an exported archive and passes `coglet inspect` / replay checks.
