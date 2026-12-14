# Managed MCP lease gateway

Hub-side implementation of the `SoftmaxMCPHost` lease contract
(`apps/softmax-mac/MCPHost/README.md`, `spec/capabilities/browser-mcp-macos.md` §2).

- `POST /v1/mcp/lease` — node-authenticated (`Authorization: Bearer <node credential>`); body
  `{"adapter":"SoftmaxMCPHost","server":"gmail","account":"work"}`. Creates a hub-side Composio
  direct-tools session (`POST /api/v3.1/tool_router/session`: `toolkits.enable`, `tools.<toolkit>.enable`,
  `connected_accounts.<toolkit>`, preset fields) and returns a random 256-bit `sml1_` token.
- `POST /mcp/v1/gateway` — the returned `endpoint`; bearer = lease token only. Single JSON-RPC object,
  methods `initialize`, `notifications/initialized|cancelled`, `ping`, `tools/list`, `tools/call`.
- `POST /v1/mcp/lease/revoke` — a node revokes the lease named by its own token.
- Operator API: `Gateway::revoke_lease`, `revoke_node`, `update_policy` (conservatively revokes every
  lease), `sweep`, `retry_vendor_deletions`, `audit_snapshot`. Policy replacement and revocation
  fence lease publication across vendor IO, including change-then-restore. Revocation suppresses
  results from previously admitted requests. Per-lease dispatch is serialized; revocation marks
  the lease before waiting for any admitted bounded upstream attempt to finish. Queued attempts
  recheck authority inside that gate. Revocation cannot undo an external write already dispatched.

The vendor API key lives only in `ComposioVendor`. Bodies are checked in both encoded and decoded
JSON/SSE form. SSE reads finish at the matching response without waiting for connection EOF.
The official API origin `https://backend.composio.dev` accepts the exact live v3.1
MCP path `/tool_router/{session_id}/mcp`; the documented older
`https://app.composio.dev/tool_router/v3/{session_id}/mcp` is also statically pinned.
Neither destination is learned from a vendor response. Creation and forwarding
require the exact origin, session and path (no query, fragment, userinfo or
alternate port). Administrator-configured private API origins keep their own
origin with only the older `/tool_router/v3/{session_id}/mcp` path. Redirects are disabled. This follows the
[documented session response](https://docs.composio.dev/reference/api-reference/tool-router/postToolRouterSession);
it is not a live-vendor compatibility qualification.

## Explicit hub-side launch

Build/run `cargo run --locked -p coglet-hub --bin coglet-mcp-gateway -- /absolute/config.json` on the
hub, not the Mac. Both the configuration and vendor-key file must be current-user-owned regular
single-link `0600` files. Alternatively, omit `vendor_key_file` and set
`"vendor_key_env": "COMPOSIO_API_KEY"` to consume the fixed broker export in memory;
exactly one source is required, and other environment names are refused. Launch
that process under `token-broker exec --scope user/composio-softmax-acceptance`
with an audit reason; never write the vended key to a file. Symlink final
components, unsafe permissions and oversized files fail
before listening. No secrets are accepted in command arguments; no credentials are logged.
The service is opt-in and is NOT automatically started by `coglet-hub` or Softmax.app.

Closed config shape (values below are placeholders, not provisioned integrations):

```json
{
  "bind": "127.0.0.1:9447",
  "public_gateway_url": "https://your-hub.example/mcp/v1/gateway",
  "composio_api_base_url": "https://backend.composio.dev",
  "vendor_key_file": "/absolute/private/composio.key",
  "cleanup_directory": "/absolute/private/mcp-sessions",
  "node_credential_sha256": {"node-id": "<64 lowercase hexadecimal characters>"},
  "servers": {
    "gmail": {
      "toolkit": "gmail", "vendor_user_id": "your-vendor-user-id",
      "reviewed_tools": ["GMAIL_FETCH_EMAILS"],
      "accounts": [{"id": "work", "label": "Work", "connected_account_id": "your-connected-account-id"}],
      "nodes": ["node-id"]
    }
  },
  "lease_ttl_secs": 300
}
```

Optional per-server `required_arguments` maps a reviewed tool name to exact
top-level JSON argument values, for example
`{"GOOGLECALENDAR_CREATE_EVENT":{"calendar_id":"dedicated-test-calendar","attendees":[],"send_updates":false}}`.
Missing or unequal values refuse before upstream dispatch; the gateway never
fills defaults or overwrites guest arguments. These restrictions are copied into
the revocable lease, not accepted from the node. They narrow a reviewed tool's
target but do not replace native per-operation write consent or schema review.

Use high-entropy node credentials (at least 256 random bits), never a password hash. Provision
the node credential via its Keychain and the vendor API key through the hub's secret provisioning
system. The key file contains only the key and optionally one trailing newline. Restart to load
policy/key changes; in-process embedders use `update_policy`/revocation APIs. SIGINT/SIGTERM close
the listener and revoke leases. Failed vendor deletions retry every 30 seconds and once at
shutdown; unreconciled shutdown cleanup exits nonzero. Provision `cleanup_directory` as a
current-user-owned `0700` directory; the service requires it and holds an exclusive owner lock.
Its `0600` SQLite journal (FULL synchronous commits) retains at most 1,024 external-session
obligations, counting creation intents, live sessions, failed deletions and unknown outcomes.
An intent is committed BEFORE vendor creation and the session identifier BEFORE lease publication.
Full capacity refuses new vendor creations, including after restart. Recovery moves previously
active sessions into deletion work; it does not restore any node bearer tokens. Cleanup retries
at most 32 known sessions per pass, serially, with durable round-robin ordering so failures do
not starve later records. Individual vendor requests have bounded deadlines, but a full pass
can take 32 times that deadline; shutdown is not claimed immediate. Any custody write error
latches issuance and clean-shutdown reporting off until restart. Failed retirement transitions
are retained in a bounded live retry set as well as their existing durable record, so restoring
disk writes allows live cleanup without pretending that the owner remained healthy.

A crash/timeout between POST and recording its response leaves an UNKNOWN creation intent.
It remains charged and is never automatically retried or silently discarded. The vendor has
no qualified idempotency/inspection contract here; unknown outcomes require out-of-band operator
reconciliation. Do not delete the journal or reset unknown rows to claim clean shutdown. Known
vendor IDs are restricted storage, not logs; OAuth/API credentials and node tokens are never
stored. The private directory and host account are trusted, not hostile same-UID code. Library
`Gateway::new` remains an ephemeral test seam; production uses `with_journal` and `SessionJournal::open`.
Deploy a trusted HTTPS terminator before any node uses this
service; the cleartext listener refuses all non-loopback binds. The Mac helper still opens no TCP
listener. TLS/proxy administration and deployment are separate from this executable.

Lease creation is reserved under the policy lock **before** vendor IO: active leases plus
in-progress creations are capped at 16 per node and 1,024 globally by default. Each node
can start at most 32 creation attempts per 60-second window, including failed attempts;
revoking a lease does not replenish that budget. A clock rollback does not reset it.
Budgets are in memory (restart resets them); this is not durable abuse accounting.
The executable rejects duplicate node credential hashes; the library fails authentication
closed whenever a credential matches more than one node in an initial or updated policy.
Callers embedding `Gateway` must run `sweep()` independently: issuing requests never
trigger vendor cleanup, so unauthenticated callers cannot drive external deletion IO.
Expired but unswept leases conservatively retain their capacity slot.

Tests: `cargo test --test integration -p coglet-hub   -- mcp_gateway:: mcp_gateway_authority::
--test mcp_gateway_streaming --test mcp_gateway_process --test mcp_gateway_dispatch
--test mcp_gateway_issuance --test mcp_gateway_cleanup`; decoded-secret tests are in the library.

## Not done (deployment/integration gaps)

- No automatic `coglet-hub` startup, enrollment/Keychain provisioning, or deployment.
- Node-facing listener is plain TCP: TLS termination must sit in front, and it must not add headers outside
  the allow-list (e.g. `x-forwarded-*` are rejected with 400). Only loopback binds are admitted.
- Lease bearer/revocation state is intentionally in memory: restart drops all node leases. Vendor
  session custody is durable, but unknown creation outcomes still require operator reconciliation;
  no live inspection/idempotency semantics or operator reconciliation UI has been qualified.
- Never run against the real Composio API (no key available here); session response handling and
  `connected_accounts` pinning follow the public docs but are unverified live. Real-vendor MCP framing
  (SSE, `Mcp-Session-Id`) is only exercised against a fake.
- No node-credential failure rate limiting; no `local_stdio` secret leases (`kind` is rejected).
- Reviewed tool lists here are a hub-side superset gate; the app's `schema_sha256` manifest is separate and
  not cross-checked.
