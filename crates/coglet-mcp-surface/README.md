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

Plain `http` is refused to every address, `127.0.0.1`, `[::1]` and `localhost`
included: such a server could run as the adapter's user, read every account's
secret and rewrite the pin manifests. The adapter cannot tell where an `https`
URL leads either, so do not point one at a server running as that user.

On Linux (x86_64 and aarch64) the adapter can instead launch the server itself,
sandboxed, and talk to it over stdin and stdout:

```json
{"server": "notes",
 "pins": "/etc/coglet/notes.pins.json",
 "transport": {"kind": "local_stdio",
               "command": "/opt/notes/bin/notes-mcp",
               "args": ["--stdio"],
               "cwd": "/srv/notes",
               "allow_read": ["/opt/notes"],
               "allow_write": ["/srv/notes"],
               "env": {"LANG": "C.UTF-8"}}}
```

Only `command` is required. It is an absolute path to an executable that group
and others cannot write. The server gets `PATH=/usr/bin:/bin` and `env`, no
other variable and no inherited descriptor, and its stderr is discarded. `cwd`
defaults to `/` and grants no access by itself. An account may not have a
`bearer_file`; do not put secrets in `env` or `args`.

### What the server may do

Files, by Landlock: run `command`; read and run what is under `/lib`, `/lib64`,
`/usr/lib`, `/usr/lib64` and `allow_read`; read `/etc/ld.so.cache` and
`/dev/urandom`; use `/dev/null`; read and change what is under `allow_write`.
Everything else is refused, `/proc` included. A script's interpreter, and
libraries kept elsewhere, must be listed in `allow_read`. Listed paths must
exist when the server starts. A server that looks up host names also needs the
resolver files, such as `/etc/resolv.conf`, in `allow_read`.

The configuration is refused if `cwd`, `allow_read` or `allow_write` is, holds
or lies in the configuration file, the `--state` directory, the kill file, the
socket or any server's pin manifest or `bearer_file`. `allow_write` may also not
hold the directory of any of these files (the state directory has no such rule),
nor any local server's `command` or the adapter's executable. No `command`,
`allow_read` or `allow_write` path may lie inside any server's `allow_write`. It does
not know the runtime's own
files: keep them out of these lists.

Processes, by seccomp: no `ptrace`, no access to other processes' memory, and no
signals to other processes (`tgkill` within the server's own process is
allowed, in its first process only). No new session or process group, so that stopping the server stops all
it started. No Unix sockets, except stream `socketpair`: through a local service,
such as a user's service manager, the server could leave the sandbox. No
`io_uring` and no kernel keyrings. No change of mode, owner or extended
attributes by path, its own files included, since Landlock does not cover those.
It can still see that a file exists and its size and times, and reach System V
and POSIX message queues and shared memory of its user.

The adapter makes itself undumpable on Linux, so other processes of its user
cannot trace it or read its memory.

### Kernel requirements and network limits

The server is not started unless the kernel has Landlock ABI 3 (Linux 6.2) and
seccomp filters. The network is **not** closed:

| Landlock ABI | Refused in addition |
|---|---|
| 3 (6.2) | nothing: TCP, UDP and other sockets work, to this host too |
| 4 (6.7) | TCP bind and connect |
| 6 (6.12) | abstract Unix sockets and signals outside the sandbox |

UDP is never restricted. Treat whatever this host serves over the network
without authentication as reachable by the server.

The server is launched when the adapter starts, unless the kill file exists. It
is killed with everything it started on the kill file or the kill switch, when a
call to it is cancelled or times out, and when the adapter closes; one that exits
or is killed for a failed call is started again after 5 seconds. If the adapter
itself is killed, the server gets `SIGTERM`, but processes it started may live
on. The executable is not fingerprinted: whoever can replace it decides what
runs, within the sandbox.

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
