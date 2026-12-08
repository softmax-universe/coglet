# Request-time Linux Realtime broker accessor

This deployment adapter joins the reviewed hub `BrokerSecretStore` to the hub's
existing enrolled `ubuntu` broker identity. It does not enroll `cogletd`, share
its broker client credential, alter sudo, vend on startup, or modify router state.
It is Linux-only and not part of the macOS app bundle.

## Required invariants

- The hub retains route serialization and fresh `SecretAccess` authorization
  before invoking its host accessor. Only short-lived provider tokens reach apps.
- The root-controlled socket accepts only the configured cogletd UID. The client
  authenticates the root-created systemd listener by kernel peer credentials.
  `SocketUser=ubuntu` changes filesystem ownership, not listener peer credentials.
- This is a trusted-local secret accessor, not a second network mint endpoint.
  The only requests are OpenAI/Gemini selectors plus an absolute same-host
  monotonic deadline. No arbitrary scope, command, environment or URL is accepted.
- Keys travel only in bounded private pipe/socket IPC. Stderr/stdout journals and
  core dumps are disabled; no key cache, shell interpolation or key files exist.
- The client keeps its write half open. EOF/extra input cancels acquisition; queued
  expired or disconnected requests cannot launch the broker. The server watches
  cancellation throughout acquisition and kills/reaps its child process group on
  cancellation, deadline, overflow or failure. Broker descendants must not escape
  their process group. Do not interpret this as process-isolation against a
  malicious already-enrolled broker owner.
- The eight-second acquisition budget includes queue wait. Configure the Rust
  accessor with `timeout_secs: 10` and `python_executable: /usr/bin/python3`, so
  ordinary bridge failure/cleanup finishes within the enclosing secret custody.
  Its own process-group timeout remains fail-closed. Abrupt whole-hub termination
  is detected through socket EOF; this is not a distributed revocation lock.
- Preserve other deployment owners, app identities, grants and WALs. A source
  merge and unit pass do not prove real provider or installed-app readiness.

## Suggested mechanism: current hub

The supplied units pin the observed hub cogletd UID **988**; verify with
`getent passwd cogletd` before installation. `ubuntu` is the already enrolled
broker owner. The client default accepts root UID **0** because systemd PID1
creates/listens on the inherited socket. Both script and unit files, and the
socket's parent directory, must be protected against modification by cogletd.
The broker owner's existing executable and enrollment remain under that owner's
custody; no new identity or copied credential is created.

After independent review, green CI and merge, use the normal hub release owner
to ensure `/home/ubuntu/.config/token-broker/sessions` exists (`install -d -m 0700 -o ubuntu -g ubuntu /home/ubuntu/.config/token-broker/sessions`, required by `ReadWritePaths=` so `token-broker`'s `O_RDWR` session-capability lock file works while `/home/ubuntu/.config/token-broker/token` and the rest of `/home/ubuntu` stay `ProtectHome=read-only`), install `scripts/realtime_broker_bridge.py` root-owned mode 0755 at
`/opt/coglet/bin/realtime-broker-bridge`, and install these two root-owned units in
`/etc/systemd/system/`. Verify with `systemd-analyze verify`, reload systemd and
enable/start only `coglet-realtime-broker.socket`. Service startup is lazy and
must not acquire keys before an authorized mint. Stopping both units revokes
this accessor; `KillMode=control-group` retires every service child.

In the existing reviewed host policy's `realtime.broker`, select that script as
`executable`, `/usr/bin/python3` as `python_executable`, timeout 10, and the two
closed provider bindings documented in
[the hub backend](../../crates/coglet-hub/src/realtime/README.md).
Do not replace unrelated live config or an active deployment owner's service.
Deploy a merged hub binary containing PR528 through its standard release dir
and `coglet-hub.service`, preserving a rollback binary/config. The same RPC and
original device grant remain mandatory; never vend by invoking the bridge as a
standalone diagnostic with real backing keys.

Validate account/model availability through an enrolled, explicitly granted
`hub.realtime_token` request, retain only success/expiry/provider metadata and
read both token-available states back from the signed installed mini app.
Do not print token reply payloads. The bridge does not provision app enrollment,
Composio accounts, OS consent or the signed acceptance guest.

## Fixture verification

`python3 -m unittest discover -s scripts -p test_realtime_broker_bridge.py -v`
exercises actual Linux credentials, inherited listeners, both exact Rust argv
bindings, unauthorized UID/scope/command refusal, no inherited-key reuse,
empty/invalid/overflow responses, child/descendant cleanup, cancellation before
accept and during acquisition, and queue-inclusive absolute expiry. These are
non-production canaries; no live broker/vendor request is made.

`systemd-analyze verify deploy/realtime-broker/coglet-realtime-broker.socket deploy/realtime-broker/coglet-realtime-broker.service`
checks unit syntax, not installed service custody or live enrollment.
