# Opt-in local socket adapter

`socket_adapter.py` wraps the real Producer, not MCP stdio. Nothing starts by
importing or merging it. A trusted local supervisor may explicitly start:

```sh
python3 -B skills/avatar-maker/socket_adapter.py \
  --socket /absolute/private-runtime/maker.sock \
  --store /absolute/private-data
```

Both directories must already exist, be real mode-0700 directories owned by the
process user, and have supervisor-controlled ancestors. The socket is mode 0600.
Use a dedicated store (not a shared workspace). Never choose either path from
HTTP/model arguments. The adapter refuses existing socket paths, including stale
ones; a supervisor must verify no process owns one before removing it. SIGTERM
and normal teardown close connections and remove only this instance's socket.
Store data and the stable lock file remain. No installation or activation is
performed by this command's tests.

Each connection carries exactly one UTF-8 JSON object, terminated by write EOF:

```json
{"binding":{"owner":"opaque-owner","cogent":"immutable-id","conversation":"chat-a"},"name":"avatar_make","arguments":{"brief":"make main #123456"}}
```

The trusted caller derives all three binding values after its existing session
and ownership checks; the socket is not an authentication service. Owner and
Cogent are 1–256 character strings; conversation is 1–64 ASCII alphanumeric or
hyphen characters. Model arguments cannot override binding. The stable storage
namespace includes all three values. Only `avatar_make`, `avatar_edit`,
`avatar_preview`, `avatar_current` exist. No select, undo, export, person flag,
provider, subprocess command or arbitrary address is accepted.

One response is returned before closing:

```json
{"outcome":"ok","response":{"candidates":[],"current":{"revision":0,"selected":null}}}
```

Other outcomes are the closed single-field envelopes `invalid`, `conflict`,
`quota`, `unavailable`. Validation details, identities and filesystem errors are
never returned or logged. Existing Maker validation and atomic draft quotas are
unchanged. The adapter serializes all requests (therefore each namespace) and
holds an exclusive store lock. Each request owns a child process and its own
Producer/SQLite connection, closed before response. A timed-out child is killed
and joined. No shared mutable Conversation or unbounded worker pool exists.

Requests and responses are capped at 256 KiB. A connection has a 14 second total
budget inside the caller's 15 second I/O deadline. The listen backlog is eight;
only one connection executes at once. At most 64 persistent scope directories
are admitted, with the existing 24-draft limit in each. No eviction silently
loses candidate handles. New scopes at capacity return quota. There are no
retries: a timeout/disconnect can follow a committed edit. Refresh current state;
a lost draft handle is not guaranteed recoverable. Restart preserves drafts,
quotas and namespace isolation. Revert/unset the caller's optional socket setting
to stop using it without deleting authoring data.

## Disposable verification

```sh
python3 -B -m unittest discover -s skills/avatar-maker -v
```

`check_listener.py` accepts an external checkout and its existing disposable
Python fixture launcher (socket and store positional arguments). It copies that
checkout to a temporary directory, replaces **only** the fixture launcher with
an exec of this production adapter, then runs the supplied listener test command.
No listener source/assertions are changed, no external files enter this source
tree, and the temporary fixture is removed. Invoke with `--checkout CHECKOUT
--fixture RELATIVE_LAUNCHER -- TEST_COMMAND...`; pin the external checkout to the
reviewed listener revision. This is an integration check, not an installed-host
proof. Keep private consumer names, source and paths out of public test logs.

## Activation contract

The consuming host's optional startup socket setting must point to the exact
socket above, provisioned by its authorized operator. With that setting absent,
its existing unavailable behavior remains. Qualify the actual listener against
this adapter in a private disposable fixture before enabling it. The browser
must mount only in the matching private owner/Cogent/conversation, discard late
responses on switch/signout and clear state on teardown. Do not advertise a
capability before private delivery and lifecycle integration are qualified.

Selection and undo remain denied until independent person-control ingress is
reviewed; neither cookies nor a JSON consent flag supply it. No grants, auth,
live-service configuration, appearance selection or deployment changes here.
Compact swatches are not full-avatar/native-renderer qualification. This adapter
is not a compact-only rollout: full-avatar rendering and authorized deployment
remain explicit activation requirements, not claims made by socket tests.
