# coglet-mcp-surface

Mounts MCP servers (local stdio or Streamable HTTP) as a Surface 0.2 peer on any
Unix host, under the ADR-0049 trust rules in
`spec/capabilities/browser-mcp-macos.md` section 2. It does not replace the macOS
`SoftmaxMCPHost`, and `softmax-runtime` still reserves `mcp.*` for that host.

The supervisor opts in by running a runtime `SurfaceListener` with a
`SurfaceBinding` for this surface, the `surface-0.2` contract profile and the
pinned `spec/catalogs/mcp.catalog.v1.json`, then launching:

```
coglet-mcp-surface --config mcp.json --socket /run/x/mcp.sock --runtime-uid 1000 \
  --surface surface:<64 hex> --coglet coglet:<64 hex> --state ./state \
  [--kill-file PATH] [--grant-seconds N] [--approve-writes-at-terminal] \
  [--allow-unsandboxed-stdio] [--reset-kill]
```

The configuration, pin manifests and secret files must be `0600` files owned by
the adapter's user.

```json
{"servers": [{
  "server": "files",
  "pins": "/etc/coglet/files.pins.json",
  "transport": {"kind": "local_stdio", "command": "/usr/bin/files-mcp",
                "sha256": "<sha256 of the executable>", "args": [], "env": {}},
  "accounts": [{"id": "work", "label": "Work",
                "secret_env": {"TOKEN": "/etc/coglet/work.token"}}]
}]}
```

An HTTP server uses `{"kind": "remote_http", "url": "https://..."}` and an
account's `bearer_file`. A pin manifest is
`{"pins": [{"server", "tool", "schema_sha256", "effect", "approval"}]}`, where
`effect`/`approval` is `read`/`none` or `write`/`person`, and `schema_sha256` is
the SHA-256 of the tool's `inputSchema` as compact JSON with sorted keys.

Limits:

- Without `--approve-writes-at-terminal` every `mcp.write_call` is refused.
  Approval must happen within the action's deadline.
- **Local stdio servers are not isolated, and `--allow-unsandboxed-stdio` is
  required to start them.** They run as the adapter's user with a scrubbed
  environment and their own session, but no filesystem or network sandbox. A
  malicious server can rewrite the pin manifests (read at the next start) and
  read every account's secret files. This falls short of ADR-0049's rule that
  servers can never write pins, so allow only servers you would run yourself.
- The executable pin covers the `command` bytes, not scripts or packages that
  its arguments load.
- Argument schemas may use only the keywords in `src/schema.rs`; a tool with any
  other keyword (for example `$ref` or `pattern`) is refused.
- HTTP has no standing GET stream: unannounced or HTTP-only changes are seen
  within 30 seconds, and every call re-lists tools before dispatch.
- A connection idle for 300 seconds is closed. It is reopened 30 seconds later
  to re-list tools and check status, then closed again.
