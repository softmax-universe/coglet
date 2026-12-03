# Trusted-local live gateway-origin readiness (`coglet-gateway-readiness/1`)

Bounded prerequisite for a configured gateway host. NOT that host, NOT an ADR-0033
producer method, NOT a hub/adapter/guest method; no frozen schema changes.

- Opt-in router-service config member `readiness: {"socket": abs path, "uid": N, "target": "<coglet>"}`.
  Startup fails if the target has no `gateway_origin`, the path is relative, the parent
  is not an owned 0700 dir, a live foreign listener exists, or any member is unknown.
- Private Unix socket (0600). Kernel peer UID must equal `uid` (closed before a read).
  One request per connection, <=1024 bytes before newline, 2 s read deadline, <=4 concurrent
  workers, reply <=8192 bytes before newline (server-produced replies remain <8192 bytes).
  Limits are checked even when the final read contains the newline. Both client and server
  deserialize original bytes directly, rejecting duplicate members at nested levels too.
  Connect uses nonblocking immediate admission: saturation/ambiguous progress refuses without
  waiting or reclaiming a live path. Client read/write work has a 3 s absolute deadline.
- A stable private no-follow/unaliased `.lock` file is exclusively locked through endpoint
  lifetime. Stale sockets are reclaimed only under that lock after exact ConnectionRefused
  and matching inode/device; live/ambiguous listeners and non-sockets are preserved. The
  immediate parent must be owned 0700; trusted ancestor provisioning remains required.
- `ReadinessEndpoint::start` returns an owned worker handle. Drop stops acceptance, joins
  the bounded readers and releases the socket/lock. The daemon drops the serving guard
  immediately when serve ends, before endpoint drain, then drops the worker.
- Request: `{"version":1,"method":"gateway_origin_ready","target":T,"challenge":<64 hex>,"expect_instance":null|<64 hex>}`.
  Closed object, duplicate/unknown members refused. Read-only: no write, successor or probe patch.
- Success reply (all members): `version, ok, challenge (echo), daemon_instance (per process),
  session_epoch (per authenticated hub connection), target, lifecycle (running|paused),
  gateway_origin {trace_id, coglet, code_hash, manifest_hash, code_tree_hash}`.
  Failure: `{"version":1,"ok":false,"challenge":null,"error":{"code","retryable"}}`; codes
  `invalid_argument|permission_denied|conflict|unavailable`.
- The tuple is `RuntimeService::gateway_origin()` of the already opened/recovered service, read
  under the existing per-target service mutex (500 ms bounded try-lock) and required to equal the
  configured pin. Absent service, absent/different adopted policy, not installed, stopped/faulted
  lifecycle, or no serving hub connection => `unavailable`/`conflict`. Never opens a service,
  reads the WAL, or echoes config.
- Client helper `GatewayReadiness::{fresh_challenge, query, require_origin}` checks socket owner,
  server peer UID, challenge/target echo and optional `expect_instance`.

## Limits (do not claim shipping readiness)

- `session_epoch` is not cryptographically bound to the hub host's own QUIC connection; that needs
  a channel-binding accessor on `coglet_proto::Session` (separate reviewed change). Until then a
  host must treat any reconnect, daemon exit or epoch/instance change as not-ready and re-check.
- Same-UID local processes are trusted (kernel peer credentials + 0700 directory only).
- A reply is a point-in-time sample. Retained-record validation happens at service open
  (`validate_gateway_origin`), not per sample.
