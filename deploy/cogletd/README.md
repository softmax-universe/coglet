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
(then only closure/integrity is proven, not replay); archive confidentiality at rest
relies on the encrypted state volume and the 0700 backup root, not on archive
encryption; off-host copy is not implemented.
