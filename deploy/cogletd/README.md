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
