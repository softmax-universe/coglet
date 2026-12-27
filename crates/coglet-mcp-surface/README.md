# coglet-mcp-surface

Mounts MCP servers reached over https (Streamable HTTP), or [run sandboxed on
Linux](#local-servers), as a Surface 0.2 peer on
a Unix host, under the ADR-0049 trust rules in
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

## Local servers

Plain `http` is refused to every address, loopback included, and do not point an
`https` URL at a server running as the adapter's user: it could read the secrets
and rewrite the pins. On Linux (x86_64 and aarch64) the adapter can instead
launch the server itself, sandboxed, and talk to it over stdin and stdout:

```json
{"server": "notes", "pins": "/etc/coglet/notes.pins.json",
 "transport": {"kind": "local_stdio", "command": "/opt/notes/bin/notes-mcp",
               "args": ["--stdio"], "cwd": "/srv/notes", "env": {"LANG": "C.UTF-8"},
               "allow_read": ["/opt/notes"], "allow_write": ["/srv/notes"]}}
```

Only `command` is required: an absolute path to an executable that group and
others cannot write. The server gets `PATH=/usr/bin:/bin` and `env`, no other
variable or descriptor, and its stderr is discarded. `cwd` defaults to `/` and
grants no access. An account may not have a `bearer_file`; put no secret in
`env` or `args`.

**Files** (Landlock). The server may run `command`; read and run what is under
`/lib`, `/lib64`, `/usr/lib`, `/usr/lib64` and `allow_read`; read
`/etc/ld.so.cache` and `/dev/urandom`; use `/dev/null`; and read and change what
is under `allow_write`. A script's interpreter, libraries kept elsewhere and, to
look up host names, files such as `/etc/resolv.conf` belong in `allow_read`.

The configuration is refused if `cwd`, `allow_read` or `allow_write` is, holds
or lies in the configuration file, the `--state` directory, the kill file, the
socket or any pin manifest or `bearer_file`. `allow_write` may also not hold the
directory of those files, any local server's `command` or the adapter's
executable; and none of those files, a `command` or an `allow_` path may lie
inside an `allow_write`.
The adapter does not know the runtime's files: keep them out yourself.

**Processes** (seccomp). No `ptrace`, access to other processes' memory or
signals to them (`tgkill` within its first process only); no new session or
process group; no Unix sockets but stream `socketpair`, so no local service can
act for it; no `io_uring` or keyrings; no change of mode, owner or extended
attributes by path, its own files included, as Landlock does not cover those.
It can still see that a file exists and its size, read and set its times, and
reach System V
and POSIX message queues and shared memory of its user. Do not run the adapter as
root: the server would keep its capabilities. The adapter itself is
undumpable: its user's other processes cannot trace it or read its memory.

**Kernel and network.** The server is not started without Landlock ABI 3 (Linux
6.2) and seccomp filters. The network is **not** closed:

| Landlock ABI | Refused in addition |
|---|---|
| 3 (6.2) | nothing: TCP, UDP and other sockets work, to this host too |
| 4 (6.7) | TCP bind and connect |
| 6 (6.12) | abstract Unix sockets and signals outside the sandbox |

UDP is never restricted, so treat whatever this host serves without
authentication as reachable.

The server starts with the adapter, unless the kill file exists. It is killed
with all it started on the kill file or kill switch, a cancelled or timed-out
call and on close; after it exits or fails it is started again in 5 seconds. If
the adapter is killed, the server gets `SIGTERM`, but its children may live on.
The executable is not fingerprinted.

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
