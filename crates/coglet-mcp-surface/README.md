# coglet-mcp-surface

Mounts MCP servers reached over https (Streamable HTTP) as a Surface 0.2 peer on
any Unix host, under the ADR-0049 trust rules in
`spec/capabilities/browser-mcp-macos.md` section 2. It does not replace the macOS
`SoftmaxMCPHost`, and `softmax-runtime` still reserves `mcp.*` for that host.

The supervisor opts in by running a runtime `SurfaceListener` with a
`SurfaceBinding` for this surface, the `surface-0.2` contract profile and the
pinned `spec/catalogs/mcp.catalog.v1.json`, then launching:

```
coglet-mcp-surface --config mcp.json --socket /run/x/mcp.sock --runtime-uid 1000 \
  --surface surface:<64 hex> --coglet coglet:<64 hex> --state ./state \
  [--kill-file PATH] [--grant-seconds N] [--approve-writes-at-terminal] [--reset-kill]
```

No server is contacted while the `--kill-file` path exists, at launch too.

## The grant ends

The adapter gives the coglet one grant, at launch. It ends `--grant-seconds`
after the adapter starts serving the runtime link; the default is 86400 (one
day). From then on every MCP call is refused, although the process stays up and
connected. The adapter prints one line to stderr when that happens. Nothing
renews the grant: restart the adapter to get a new one.

The configuration, pin manifests and secret files must be `0600` files owned by
the adapter's user.

```json
{"servers": [{
  "server": "files",
  "pins": "/etc/coglet/files.pins.json",
  "transport": {"kind": "remote_http", "url": "https://files.example.com/mcp"},
  "accounts": [{"id": "work", "label": "Work",
                "bearer_file": "/etc/coglet/work.token"}]
}]}
```

A pin manifest is
`{"pins": [{"server", "tool", "schema_sha256", "effect", "approval"}]}`, where
`effect`/`approval` is `read`/`none` or `write`/`person`, and `schema_sha256` is
the SHA-256 of the tool's `inputSchema` as compact JSON with sorted keys.

## Local servers are left out

There is no local stdio transport, and plain `http` is refused to every address,
`127.0.0.1`, `[::1]` and `localhost` included. A server on this host running as
the adapter's user could read every account's secret and rewrite the pin
manifests, and ADR-0049 says servers can never write pins. Local servers need a
separate user or a sandbox first. The adapter cannot tell where an `https` URL
leads, so do not point one at a server running as the adapter's user.

## Limits

- Without `--approve-writes-at-terminal` every `mcp.write_call` is refused.
  Approval must happen within the action's deadline.
- Argument schemas may use only the keywords in `src/schema.rs`; a tool with any
  other keyword (for example `$ref` or `pattern`) is left out of the catalog,
  refused, and logged.
- There is no standing GET stream: unannounced changes are seen within 30
  seconds, and every call re-lists tools before dispatch.
- Each session is kept and re-listed every 30 seconds, used or not. A server that
  fails is retried every 5 seconds.
