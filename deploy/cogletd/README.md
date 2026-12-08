# cogletd deploy artifacts (synthetic-tested, not deployed)

Source-controlled units and scripts for the final default executor. Nothing here
is installed or started by CI or by an agent; the deployment card owns live
install and the authenticated pool/vault end-to-end proof.

| File | Purpose |
|---|---|
| `systemd/cogletd.service` | `cogletd --router-service /etc/cogletd/router.json`; ordered after the pool proxy and vault, preflight on every start, SIGTERM then bounded SIGKILL |
| `bin/cogletd-preflight.sh` | Refuses to start unless `/var/lib/cogletd` is its own dm-crypt mount, owned by `cogletd`, mode 0700, not a symlink |
| `systemd/cogletd-backup.{service,timer}` + `bin/cogletd-backup.sh` | Nightly: stop, `coglet backup`, always restart, `coglet verify-backup` into a throwaway isolated root, prune only verified old pairs |
| `backup.example.json` | Shape of `/etc/cogletd/backup.json` |

## Host prerequisites (operator)

A `cogletd` system user; `/var/lib/cogletd` and `/var/backups/cogletd` each their
own dm-crypt mount owned by `cogletd`, mode 0700 (both are checked by
`cogletd-preflight.sh`; the backup script refuses to touch the daemon if the backup
root fails it). systemd creates `/var/log/cogletd` (`LogsDirectory=`). The backup
unit runs as root only to stop/start `cogletd.service`; `coglet backup` and
`verify-backup` run as `cogletd` through `runuser`.

## Build and install (operator, by hand, outside CI)

```
cargo build --locked --release -p coglet-runtime --features native-engine --bin cogletd
cargo build --locked --release -p coglet-cli --bin coglet
install -m0755 target/release/cogletd target/release/coglet /opt/coglet/bin/
install -m0755 deploy/cogletd/bin/*.sh /opt/coglet/bin/
install -m0644 deploy/cogletd/systemd/* /etc/systemd/system/
```

A featureless `cogletd` refuses native scheduling; it never falls back to a mock.
Engine, profile and budgets are pinned in the per-target `native_schedule` of
`router.json`, not in the unit or environment. The unit carries no credential:
provider and AWS secrets are resolved at dispatch by the host gateway adapter.

## Hub Work startup ordering and expiry recovery

Required invariant: a router-only hub policy (absent/null `work_adapter`) must
not depend on a Work socket. A configured Work adapter must retain its startup
ordering fence, current authority and real runtime negotiation. Running
`cogletd --router-service` does not imply router-only operation: native scheduling
can bind the configured Work socket in that same process. Do not remove a
configured Work dependency merely because the daemon uses `--router-service`.

Suggested mechanism: after independent review and required CI, merge through the
normal `main` merge queue before installing [the config-aware waiter](bin/cogletd-wait-work-sock.py).
Under the deployment owner's serialization, retain rollback bytes, stage the
reviewed merged file in `/opt/coglet/bin/` (the destination filesystem), set its
ownership to `root:root` and mode to 0755, verify its digest, then atomically
rename it over `/opt/coglet/bin/cogletd-wait-work-sock.py`. Never truncate/copy
over the installed script: a concurrent startup must see complete old or new
bytes. Preserve the
existing `coglet-hub.service` pre-start sequence (including `90-part2.conf` where
installed). It reads `/etc/cogletd/hub.json` as the service UID and waits at most
15 seconds for `work_adapter.socket` owned by `work_adapter.runtime_uid`. Only
an absent/null adapter skips the wait. Missing/malformed policy, malformed Work
settings, symlinks, wrong socket types and wrong owners refuse startup. This is
only an ordering probe: it does not connect or consume the runtime listener and
cannot establish peer readiness. The hub still authenticates ancestry,
SO_PEERCRED, current authority and the full protocol handshake. Protect policy
from concurrent replacement using its deployment owner's existing serialization.
Do not reset other `ExecStartPre` entries or install the general daemon unit over
an existing deployment's service/drop-ins.

If the configured socket disappears after authority expiry, preserve fail-closed
ADR-0027 recovery and historical receipts. Inspect the actual target's grant,
actor/ticket scopes, signed delegation and runtime status. Under the deployment
owner's serialization, use supported Authority provisioning to renew only the
approved current target scope with higher generations and a freshly signed
delegation; editing only SQLite expiry fields does not renew the signature.
Then send one fresh distinct authorized `hub.start` operation through the
supported router operator to clear `faulted`. An old applied start receipt is
historical, not a new start. Resume normal service ordering only after checking
that operation's applied receipt and `hub.status` running state. Do not delete
WALs/receipts, replay historical mutations or bypass authority to create a socket.
Existing ledger-bound gateway policy can also require current-generation operator
reconciliation; never rewrite its pinned authority just to suppress a refusal.

Deployment acceptance: verify installed bytes against the reviewed merged
commit; run the waiter as `cogletd` against live policy without connecting;
read canonical `coglet-hub.service` ActiveState/MainPID/NRestarts and the actual
socket's listening PID. Do not restart a healthy busy service solely to test this
stat-only helper. A running hub is not proof of provider credentials, app token
availability or ADR-0049 acceptance; those require the enrolled, independently
granted `hub.realtime_token` path and its release owner's live proof.

Fixture tests (no credentials, live policy, or real broker):

```
python3 -m unittest discover -s deploy/cogletd -p test_work_wait.py -v
```

## Backup contract

`coglet backup` (quiesced; the exclusive WAL lock is the proof the daemon stopped)
copies each WAL, takes every SQLite database through the online backup API (never a
raw file copy, so WAL-only commits survive), copies each content-addressed trace
receipt, and writes `manifest.json`. The manifest SHA-256 is written to a separate
file (`--digest-out`), which is the trusted pin. `coglet verify-backup` re-checks
that pin, every file digest, the exact file set, restores into a NEW root carrying
an `ISOLATED-RESTORE` marker, opens every database and WAL twice (integrity,
foreign keys, WAL chain, journal head equals the manifest), and independently
replays the newest traces on a native engine from their archived code and inputs,
comparing every state hash to the archived coglet-fs hash. It fails if fewer than
`replay.min_traces` replayed.

Never done by this tooling: activating a restore, overwriting live state, reversing
external effects (messages, provider calls), or touching private per-person stores
(they stay on their home hosts; see design.md "Private stores stay home").

Retained limits: a host that has produced no trace yet can only use `min_traces: 0`
(then only closure/integrity is proven, not replay; a trace with zero records is
refused, never counted); at least one WAL must be configured (its lock is the
quiescence proof, held until the manifest is written); the digest pin sits beside
the archive, so it detects corruption and manifest edits by anything that cannot also
rewrite the pin, not an attacker with write access to the backup root; archive
confidentiality relies on the encrypted backup volume, not archive encryption;
receipts are capped at `replay.archive_bytes`, the manifest at 16 MiB; files are read
whole, so very large databases need memory; off-host copy is not implemented. Units
are parsed and asserted by tests and have not been run under a real systemd here.
