# Trusted-local live gateway-origin readiness (`coglet-gateway-readiness/2`)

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
  waiting or reclaiming a live path. Client connect/read phases share a 3 s deadline; writes use a 2 s per-syscall timeout.
- A stable private no-follow/unaliased `.lock` file is exclusively locked through endpoint
  lifetime. Stale sockets are reclaimed only under that lock after exact ConnectionRefused
  and matching inode/device; live/ambiguous listeners and non-sockets are preserved. The
  immediate parent must be owned 0700; trusted ancestor provisioning remains required.
- `ReadinessEndpoint::start` returns an owned worker handle. Drop stops acceptance, joins
  the bounded readers and releases the socket/lock. The daemon drops the serving guard
  immediately when serve ends, before endpoint drain, then drops the worker.
- Request: `{"version":2,"method":"gateway_origin_ready","target":T,"challenge":<64 hex>,"expect_instance":null|<64 hex>}`.
  Closed object, duplicate/unknown members refused. Read-only: no write, successor or probe patch.
- Success reply (all members): `version, ok, challenge (echo), daemon_instance (per process),
  session_epoch (per authenticated hub connection), session_binding (64 lowercase hex), target, lifecycle (running|paused),
  gateway_origin {trace_id, coglet, code_hash, manifest_hash, code_tree_hash}`.
  Failure: `{"version":2,"ok":false,"challenge":null,"error":{"code","retryable"}}`; codes
  `invalid_argument|permission_denied|conflict|unavailable`.
- The tuple is `RuntimeService::gateway_origin()` of the already opened/recovered service.
  Registry and per-target mutex acquisition share one 500 ms bounded try-lock budget;
  the registry guard is released before waiting on the target. Short registry contention
  is not an immediate refusal, and target contention cannot renew the original budget.
  No sampled state is cached across either wait. The adopted origin must equal the
  configured pin. Absent service, absent/different adopted policy, not installed, stopped/faulted
  lifecycle, or no serving hub connection => `unavailable`/`conflict`. Never opens a service,
  reads the WAL, or echoes config.
- Client helper `GatewayReadiness::{fresh_challenge, query, require_origin}` checks socket owner,
  server peer UID, challenge/target echo and optional `expect_instance`. `query` requires the
  actual enrolled hub `Session` and compares its exporter binding before and after local I/O.
  No caller-supplied expected-binding string is accepted.

## Limits (do not claim shipping readiness)

- `Session::channel_binding` exports 32 bytes using the fixed TLS label
  `EXPORTER-coglet-session-channel-binding-v1` and context domain
  `coglet/session-channel-binding/v1\0`, sorted fixed-width endpoint IDs, ALPN, NUL,
  and negotiated version. Both endpoints derive the same identifier; reconnects differ.
  This is public channel identification, never authority or a reusable secret.
- `begin_serving(&Session)` checks pinned local/peer identities and enrollment, retains
  a clone, and samples its live binding while holding the service mutex. A closed
  session refuses even if the serving guard is retained. The Session constructor's
  local ID is trusted endpoint-owner input (iroh exposes the authenticated remote ID);
  production passes the actual bound endpoint ID, already checked against its key.
- Hosts must re-check after reconnect/exit. These synthetic tests do not qualify a
  configured host, provider, native canary, or full final acceptance suite.
- Same-UID local processes are trusted (kernel peer credentials + 0700 directory only).
- A reply is a point-in-time sample. Retained-record validation happens at service open
  (`validate_gateway_origin`), not per sample.
