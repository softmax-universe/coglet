# Hosted local memory composition — incomplete live bring-up

This is a narrowly scoped deployment composition built after the actual hosted
origin/main scoped-memory smoke failed. It is NOT a private Work/provider adapter,
not remote app acceptance, and not a replacement for cogletd's router identity.

Required invariants
- The existing hub kernel.db is the sole Store. Keep original identities, grants,
  admission receipts, WALs, uncertain epochs and operation IDs. Never delete a
  refusal marker or reset/rekey an installation to turn a smoke green.
- A protected local administrator provisions a fixed Witness. Linux SO_PEERCRED
  confines the 0600 socket to the service UID; hostile same-UID/root processes are
  outside the trusted embedding contract. Consumers must remain local-only: no
  plaintext results in provider requests, network forwarding or exported logs.
- Import provenance stays imported. The socket constructs every actual write
  from its separate configured local source and refuses imported-ID rebinding.
  No Git push or provider invocation exists here.
- Landed actor Write checks require Write on the entire dependency union. The
  explicit grant-local-writes command therefore provisions exact expiring union
  Write grants, not merely the local source. This genuinely expands Store-level
  authority; actual socket writes remain restricted to the local binding.
- Pending/uncertain custody always refuses ordinary execution. Only the explicit
  offline `recover-aborted` path below can terminalize a verified clean abort;
  it never resumes an attempt. Other uncertain custody requires operator inspection.
  Missing/stale heads and preparation failures cannot renew old IDs.

Suggested mechanism
  cargo build --locked --manifest-path hosted-memory/Cargo.toml
  coglet-hosted-memory init ROOT EXISTING_STORE PACKAGE READ_ONLY_SEED
  coglet-hosted-memory grant-local-writes ROOT
  coglet-hosted-memory serve ROOT

ROOT must be canonical, process-owned mode0700 under trusted parents. Initialization
preflights the complete exact seed snapshot, then retains a provisioning marker
before Authority changes. Partial provisioning is not automatically retried.
Frames are u32 big-endian length plus JSON: request <=65536 bytes, response <=131072.
`health` checks current Store session custody but explicitly does not attest native
readiness. `query` accepts a new lowercase 32-hex id, query string and optional
write {operation,id,text,revision}; it never accepts Witness/owner/source provenance.
`source-hash` computes ADR0035 code-tree identity from a protected hex file map.
`inspect-custody` opens completed WALs read-only and prints only closed failure,
status and numerical usage metadata, never input/output files or guest logs.

Actual tested boundary
Native synthetic create/write/multi-turn/fresh-process durability passed. Injected
caller provenance stayed local; imported-ID overwrite refused without another
write receipt; refusal remained unhealthy across restart. Eight escape-heavy
records produced a real 96417-byte reply, exercising the larger response bound.
Strict own-package Clippy and formatting were exercised. These are not hosted CI
or full conformance proofs.

Actual live finding
Existing 155-record brain seed was admitted to shared Store with a NEW dedicated
local memory target, without altering any prior target/key/ledger. Native initial
FTS query committed at epoch0 and returned eight authorized imported matches.
The subsequent public-marker write attempt was metadata-admitted but its actual
native epoch1 aborted at the declared compute limit100000000. Its Store begin
remains unresolved. The original head/attempt/WAL and sticky refusal are preserved;
NO local-write durability or full AC2 pass is claimed. Do not raise the retained
configuration in place, retry the uncertain attempt, delete a marker or make a
fresh identity to bypass custody. Safe explicit reconciliation/reprovisioning and
appropriately declared representative budgets were outstanding at that live run.
The offline integration below implements the bounded engineering path; it has not
been run against the live installation.

The current live corpus is the existing 155-record seed at recorded brain commit
0bd0bfe85edfe81b4aec383e405f5c4527a9756f. Current18b24414 staging is fetch-only and
not substituted into this already-admitted session. Private remote Work/provider
fences remain closed. Original hub shutdown and fresh cross-host ADR0046 proof
also remain outstanding. This source is an incomplete composition, not M1b done.

## Offline clean-abort recovery (not automatic adoption)

Stop the service first, then as its effective UID invoke:

```
coglet-hosted-memory recover-aborted /var/lib/cogletd/memory-session 1 /absolute/reservation.json
```

`reservation.json` is ONLY the exact pending head's `RuntimePin` JSON object
(`configuration`, `snapshot`, `trace`), not epoch0's completed pin
and not a terminal WAL-derived pin. Obtain it through protected administrator
inspection of the retained Store reservation, not from an untrusted client.
The file must be UID-owned, regular, unaliased, mode0600, <=64KiB, and no symlink.
Protect its parents/ACLs, as with ROOT and config; hostile same-UID/root writers
are outside the embedding contract. The CLI accepts no Witness, guest, grant,
setup, ID or clock overrides. It uses the existing private `config.json` Witness
and approved guest, and a generated fresh 32-hex recovery fence with a 60s deadline.
Current whole-union Query authority is required; no new grants are provisioned.

Recovery holds the permanent `.service.lock` used by `serve`, plus `ProtectedRoot`
through terminal verification and durable metadata publication. It requires the
existing `refused.json`, an exact sequential service predecessor (epoch0 for the
live epoch1 case), and no partial head/recovery or occupied archive. It durably
creates `recovery.pending.json` BEFORE invoking `Session::recover_aborted`.
Session authenticates full history/configuration/guest/receipts and read-only
WAL lineage and accepts only a clean effect-free rolled-back abort. The driver
independently checks the terminal Store chain with current authority, saves and
fsyncs `head.json` via `head.next` + rename, and reads back that exact head.
Only then is the unchanged refusal marker renamed to
`refused-aborted-0001.json` and synced; its inode is verified. Finally the recovery
journal is renamed to `recovery-aborted-0001.json` and synced. Output is only the
terminal head/pin and `committed:false`; no private records/logs are printed.

Failures before final journal publication leave the journal/head-next gate closed
for both health and queries, even if Store recovery already committed or the
marker was archived. The final journal rename occurs only after terminal head and
marker archive are synced; a crash around that last rename leaves either a closed
pending gate or fully published recovery. There is deliberately NO recovery
retry/automatic adoption of partially published metadata. Keep all files for explicit administrator
inspection; do not remove the gate to force readiness. A completed publication
can resume normal fresh commands using the recovered terminal head. No identity,
config, original receipts or WALs are rewritten. Aborted record IDs/revisions stay
reserved: use fresh IDs, not revision compensation or retries of failed writes.

New epoch-zero admissions explicitly select `with_representative_write_budget`;
new continuations use `advance_with_write_budget` (also for query-only batches,
so the named policy is explicit rather than silently inherited).
`memory-write-2b-v1` permits 2,000,000,000 cumulative compute units with unchanged
5-second/256-page/16-event/16,000,000-host-byte bounds. Historical setup and budget
bytes remain unchanged. This requires representative deployment qualification,
not a guarantee that the whole maximum corpus fits.

Minimal dependency-free gate controls can be executed without native libraries:

```
rustc --edition=2024 --test hosted-memory/src/service_state.rs -o "$TMPDIR/memory-state-tests"
"$TMPDIR/memory-state-tests"
cargo fmt --manifest-path hosted-memory/Cargo.toml -- --check
cargo test --offline --locked --manifest-path hosted-memory/Cargo.toml
```

These gate tests cover partial metadata states and dangling-symlink refusal only;
they are not process-kill, native recovery, or Linux deployment proof. Full-package
testing requires all locked dependencies and the native runner build environment.

## Coworld memory embedding

[FSF-2 world/skill component and local cache](../coglets/memory/README.md#opt-in-coworld-world-memory--skill-memory-fsf-2) require a separately admitted coworld target and authorization on each write/query. Never route replies through this private-corpus socket: authority, provenance and candidates-only release differ.
Hydrate the in-process cache only from committed `memory`, never pending overlays; invalidate before reads on revocation/disconnect. This does not extend `serve`, grant Write authority or enable remote access.

### FSF-5 safety and overlay data

The separately admitted coworld component now exposes `memory.query` kinds
`safety` and `agent_blocks`. Safety snapshots contain coworld/revision, world,
receipt binding and the live `(skill_id,version)` set-aside registry. Agent-block
queries expose the bounded `softmax:agent_blocks` read hook with `reset: true`: a
thin client replaces its overlay rather than treating retained records as a full
history. Authoritative removal/replacement drops stale attribution.

These are local admitted projections, not new methods on this private-memory
socket. Only trusted receipt ingestion may issue `verified_world` / `agent_block`
writes; a receipt label is data, not proof of authority. Optimizer manage-port
grants and signed artifact admission remain mandatory for rollback.
