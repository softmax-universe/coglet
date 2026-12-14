# SoftmaxMCPHost

Native Swift 6 helper using CogletSurface's existing durable adapter session.
No TCP listener or stdio-to-HTTP proxy is created. Local MCP servers use direct
newline-delimited JSON-RPC pipes. The bundled executable is named
`Contents/Helpers/SoftmaxMCPHost`.

## Build and tests

```
swift test --package-path apps/softmax-mac/MCPHost
# Real stalled subprocesses using the production watchdog (macOS and Linux):
python3 apps/softmax-mac/MCPHost/Tests/test_native_parent_watchdog.py -v
# macOS executable refusal/cleanup smoke (no successful signed auth or UI proof):
python3 apps/softmax-mac/MCPHost/Tests/native_host_smoke.py apps/softmax-mac/MCPHost/.build/debug/SoftmaxMCPHost
# Portable tests of the C proof peer only (not adapter authentication):
python3 apps/softmax-mac/MCPHost/Tests/test_native_auth_peer.py -v
# Actual Apple-signed peer + bearer gates; explicitly select an existing identity:
uv run --with cbor2 python apps/softmax-mac/MCPHost/Tests/native_host_auth.py \
  apps/softmax-mac/MCPHost/.build/debug/SoftmaxMCPHost \
  --signing-identity <existing-Developer-ID-certificate-SHA1>
bash apps/softmax-mac/scripts/build-mcp-helper.sh /path/to/Softmax.app/Contents/Helpers/SoftmaxMCPHost
```

The portable core tests also run on Linux. macOS-only authentication, Security,
AppKit confirmation, universal packaging, and actual application launch must be
qualified separately; Linux success does not establish those proofs.

`native_host_auth.py` compiles and signs a real connecting C process, derives its
Team ID from the signature, and uses the production listener. It requires
an actual complete Surface 0.2 hello for the valid signed peer plus bearer, and no
protocol bytes for wrong/missing/partial bearers, a different signed identifier,
a mismatched UID, or an endpoint retained by a child after the still-live signed
origin process relinquishes its descriptor. It checks disconnect/SIGTERM cleanup
without granting or calling any MCP operation. Signing refusal is a
failed/unavailable prerequisite,
never a skipped or successful authentication proof. Do not unlock keychains or
alter key access policy from this harness. This does not prove a universal signed
app bundle or native consent during an authenticated helper request.

## Local startup failure diagnostics

Required invariant: a failed native review must remain disabled, with its original
approval cutoff and credential custody preserved; installed history must not be
reset or replaced (normal session initialization may durably advance its epoch). A startup
stage is diagnostic evidence, never proof of authentication, account connectivity
or permission to retry. No arbitrary error descriptions, account selectors,
configuration, credentials, readiness bearers or network bodies are logged.

Settings retains the fixed app-side failure stage. The helper records closed
startup stage/event names and elapsed milliseconds in the native unified log,
including the failing stage before readiness. A refused Keychain read adds only
its numeric Security.framework OSStatus; no Keychain data or query is logged.
The inherited control protocol and its readiness timeout are unchanged.

Suggested mechanism: after an owner-authorized attempt, collect the exact build,
PID, Settings status and this local log (no new authentication or grant renewal):

```sh
/usr/bin/log show --last 15m --style compact \
  --predicate 'subsystem == "com.softmax.app" AND category == "mcp-startup"'
```

Distinguish a helper's last entered stage followed by process termination from an
explicit failure record. A watchdog or startup timeout can terminate synchronous
native work before Swift defers emit a failure. Do not infer that a credential
was absent, expired or rejected merely from an app-side helper-readiness failure.
Do not reset history, re-enroll a node, extend approval or relax trust to collect
diagnostics. `MCPStartupDiagnosticsTests` exercises the bounded rendering and
stage retention; native signed startup and connected-account proofs remain
separate acceptance checks.

## Native outbound connector

`coglet_runtime::mcp_connector::connect_mcp` connects once to the private helper
socket, validates its UID, fixed `SoftmaxMCPHost` Apple/Team identity, hardened
runtime and empty entitlement profile, and publishes the 32-byte bearer through
the caller's existing output gate. It never enables that gate or creates grants.
An absolute connection/publication deadline is checked inside output custody;
synchronous Security/libproc operations cannot be preempted by that deadline.
Off macOS the native validator fails closed.

Darwin's `LOCAL_PEERTOKEN` lookup alone does not prove a queued listener's process
incarnation. The connector additionally requires the authenticated process to
own the exact reciprocal accepted socket through `proc_pidfdinfo`, and rechecks
the audit token afterward. Missing/redacted/inaccessible ownership evidence fails
closed. This relies on the fixed trusted helper not transferring its descriptor.

The public connector requires a private, process-bound `MCPProcessCustody`
witness from `install_process_custody()`. Installation is an explicit,
irreversible whole-executable opt-in: at single-threaded executable bootstrap on
the initial thread, it checks the kernel thread count and installs a fixed
Seatbelt policy denying both `process-fork` and `process-exec`. Later threads
inherit the restriction. Failure is cached and off-macOS installation refuses;
there is no fallback or public constructor for a weaker witness. The connector
checks the witness before inspecting a path or creating any socket.

This must precede any launch-capable runtime. Installing policy after another
thread began a fork/exec cannot retroactively fence a syscall that already
passed its MAC check. Darwin's socket-to-`FD_CLOEXEC` interval is not atomic;
blocking exec (including `POSIX_SPAWN_SETEXEC`) as well as child creation closes
both inheritance paths. Do not install this policy in the app/embedded host,
which still needs to launch helpers. It does not prevent deliberate descriptor
transfer by trusted native code and is not a general sandbox. Managed callers
hand their returned stream to `OutboundAdapterSession`; the distinct app-owned
native path below consumes a sealed one-shot connection instead.

A separate native harness depends on the exact production `coglet-runtime`
library (default features disabled), signs that probe and a copy of the real
helper, then checks reciprocal authentication, wrong identifier/Team,
unhardened/entitled helper refusal, closed output custody and disconnect
cleanup. Before signing, eight isolated process modes exercise the real
installer: five positive fork/vfork/spawn/exec/SETEXEC controls,
main+new-thread post-install EPERM, and sticky initial-thread/thread-count
refusal. Proof markers detect unexpected exec replacement. These are
bootstrap-policy proofs, not tests of retroactive in-flight launch fencing.
`--custody-only` runs those eight modes without signing/helper prerequisites;
runtime unit/transport coverage runs through the runtime's own Cargo suite,
not a zero-test probe binary. The signed path does not exercise daemon CLI wiring,
approved product grants, native person consent, or a signed universal app:

```
uv run --with cbor2 python apps/softmax-mac/MCPHost/Tests/native_runtime_connector.py \
  /path/to/SoftmaxMCPHost --signing-identity <existing-Developer-ID-certificate-SHA1>
```

## Managed outbound runtime session core

`coglet_runtime::socket::OutboundAdapterSession::from_authenticated_stream`
accepts an already connected and authenticated private Unix stream, a
supervisor-provisioned `SurfaceBinding`, the durable `RuntimeService`, an explicit
peer UID and a mandatory `OutputGate`. It reuses the listener's negotiated session,
durable dispatch/read pump and disconnect path; it does not create grants.

The trusted caller must validate the helper's audit-token-bound Apple signing
identity/hardened-runtime policy BEFORE sending its 32-byte bearer, finish the
bearer preface, and only then hand over the stream. This API's kernel UID check
is defense in depth, not a substitute for either authentication step. Softmax Settings uses the dedicated app-owned path below.

The supervisor owns and joins the thread running `run_for(max_lifetime)`.
Dropping or cancelling `AdapterSessionStop` shuts down both socket directions;
policy disable must also revoke the existing output gate. There is no implicit
reconnect or retry. The finite lifetime and original three-second whole-frame
deadline fence dispatch/publication after finite service work returns, including
while waiting for output publication custody. They cannot preempt an engine or
service mutex holder. Diagnostics remain in the service phase sink; this driver
does not write to potentially blocked stderr. These library mechanisms alone do
not supply installed coglet identities, approved grants, or native integration.

## App-owned runtime attachment

The app-owned path does not manufacture a managed `OutputGate`, install receipt
or emergency obligation. `mcp_connector::NativeMcpApproval::from_trusted_supervisor`
accepts one explicit singleton installed `SurfaceBinding`, an exact subset of
the five MCP operations and a positive lifetime of at most 300 seconds. This is
a trusted-supervisor API, NOT verification of a JSON approval flag or proof of
AppKit/device-owner authentication. The signed app establishes native approval and carries its original monotonic
cutoff through setup using `from_trusted_supervisor_until`.

`connect_native_mcp` consumes that approval once, requires the bootstrap PID
custody witness, and runs the same fixed helper signer/audit-token/endpoint checks
as the managed connector. It returns a sealed `NativeMcpConnection`, not a raw
stream that can be reconnected or substituted. The bearer send, session setup
and `NativeMcpAdapterSession::run` retain the original monotonic cutoff. Neither
waiting for service custody nor starting the driver grants a fresh lifetime.

`NativeMcpAdapterSession::from_connection` requires the same reviewed binding and
operation set, an app-owned surface-0.2 service with the trusted MCP catalog and
the actual matching manifest owner. The caller supplies the SAME `RuntimeService`
used by the app/Face listeners; this API neither opens another WAL nor creates
grants. Helper capabilities remain separate from grants: advertising a write
tool never authorizes it outside the approved operation set.

The supervisor retains `NativeMcpRevoker` and the socket stop handle. Disable,
expiry, app-channel loss or runtime/helper fault must sticky-revoke publication,
cancel socket IO, then join the owned driver thread. Revocation drains the one
nonblocking publication section without acquiring service/SQL/guest custody.
No automatic retry, reconnect or re-enable exists.

The build packages the dedicated `softmax-runtime` executable as
`Contents/Helpers/cogletd`, with the existing signing identifier. RuntimeHost
keeps the supervision lock on fd 3 and passes an anonymous socketpair endpoint
on fd 4. The runtime installs PID custody on the initial thread and opens the
same service, WAL, composed catalog and Face/app listeners used by RuntimeHost.
It admits an attach command only after verifying the actual parent app's UID,
audit token, reciprocal socket ownership, same Apple Team and
`com.softmax.app` hardened signing policy. The expected Team comes from the
runtime's own validated signature. Commands are bounded and expose no filesystem
configuration or peer-claimed approval flag as an authority source.

Settings authenticates the device owner, revalidates the installed identity,
operations and pins, and launches the helper with the original approval cutoff.
The helper opens the reviewed ledger before reporting readiness. Readiness
returns the random bearer and catalog pin over the inherited app/helper socket.
The runtime compares the reviewed singleton binding and catalog pin with its
installed binding and live service, authenticates the helper before publishing
the bearer, and acknowledges once it installs the exact live helper grant.
Settings becomes enabled only on that acknowledgement. The runtime revokes,
cancels and joins on Disable, cutoff, app EOF or driver fault. Settings reaps
the helper and requires fresh review for another attempt.

In Settings, **Check installed servers** validates the signed installation.
**Review metadata access…** then offers a finite, native-authenticated session
for `mcp.accounts` and `mcp.catalog`. The attached state reports that no
servers or accounts are configured. Empty inventory exposes no call or write
grant, tool pin, executable or credentials.

If a Security or service operation fails to return after sticky revocation
and socket cancellation, the runtime exits after a 250 ms join grace. This
fallback runs in the runtime process and also covers loss of its app parent.

The helper starts its own watchdog before app authentication. It observes
socket closure without reading the launch frame, even when unread bytes remain.
Once the helper has consumed and validated the frame, the watchdog also enforces
the original approval cutoff and revokes custody on unexpected bytes. The main
loop can then perform normal cleanup. If synchronous authentication or cleanup
stalls, the watchdog forces process exit after a 250 ms grace. Forced exit
closes process descriptors but can leave the private run directory for
supervisor cleanup.

The runtime installation must already select `surface-0.2` and include the
bundled MCP artifact in its trusted catalog configuration. The identity
installer does not rewrite existing catalog or WAL pins. App-owned helper
startup rejects nonempty local inventory and managed credentials before
publishing readiness. Standalone managed provisioning continues to use its
existing configuration path.

The regular regression starts the real bootstrap and checks both listeners,
fd 3 custody, unsigned refusal and parent-channel EOF. On a macOS host with an
existing Developer ID certificate, run the opt-in signed process regression
against the built helper:

```sh
SOFTMAX_MCP_HELPER=/absolute/path/to/SoftmaxMCPHost \
SOFTMAX_MCP_SIGNING_IDENTITY=<existing-Developer-ID-certificate-SHA1> \
cargo test --test device --locked -p coglet-runtime --features native-engine  \ -- softmax_runtime_bootstrap::
  -- --ignored --exact signed::app_runtime_signed_attach_disable_expiry_and_parent_loss
```

The signed test uses a signed parent, the real runtime and the real helper with
empty inventory. It checks grant acknowledgement, a durable read and refused
action receipt, disable, expiry, parent loss, helper fault, and refusal of an
unrelated signing identifier, mismatched pin or wrong bearer. Conditional
signing success is not inferred from the portable suite. This process regression
does not exercise AppKit authentication or per-call person consent.

The Swift RuntimeHost suite boots a fresh pinned MCP installation with the real
runtime and Face session. The opt-in UI test
`testSignedInstalledMCPSettingsAttachesUnconfiguredMetadata` requires
`SOFTMAX_MCP_NATIVE_UI=1` in the test runner, an administrator-installed signed
app with a fresh pinned runtime, and a person to open Settings and complete
device-owner authentication. It exercises the actual Settings review, cancel,
attach acknowledgement and Disable controls.

## Installer-owned app identity and history

Settings no longer manufactures placeholder surface/coglet IDs or a fresh ledger
for every enable. Before native review it loads the existing private runtime's
`mcp-binding.json`, checks its singleton owner against `runtime.json` and both
speech/router bindings, and requires a distinct `surface:<64 lowercase hex>`.
All installation reads use no-follow, nonblocking descriptors and private
owner/mode/type/size checks; symlinks, hardlinks and special files refuse.

The offline installer requires an explicit operator-owned MCP surface ID:

```
python3 apps/softmax-mac/tools/provision_mcp_identity.py \
  --runtime-directory "$HOME/Library/Application Support/Softmax/runtime" \
  --surface "$REVIEWED_MCP_SURFACE_ID"
python3 -m unittest discover -s apps/softmax-mac/tools -p test_provision_mcp_identity.py
```

It provisions a separate `mcp-surface/ledger.cbor` fenced to that identity and
the bundled MCP catalog, without commands, credentials, grants, catalog edits,
daemon attachment or restarts. It exclusively reserves this installation before
writing history. Existing/partial provisioning or missing history requires
explicit reconciliation; never delete the reservation or supply an old surface
ID to obtain a blank ledger. This is installation metadata, not signed native
approval or proof that a server dependency closure is safe.

Native review displays the exact installed IDs, catalog pin, metadata operations
and five-minute duration, then requires device-owner authentication. The app
rereads the installation after authentication and before launch;
configuration carries the reviewed ledger directory/file identity and metadata.
The helper's `MCPInstalledLedger` checks those at actual descriptor acquisition,
keeps descriptor-relative custody, refuses empty-map history, and uses an
exclusive directory lock plus fsync/atomic replacement. Physical reads never
reopen a checked pathname or follow a substituted FIFO/symlink. App launches
always reopen installed history (`newIdentity: false`), never initialize it.
Missing/corrupt/replaced history fails closed; shutdown does not remove history.

Trusted ancestor custody remains required for installer metadata. Publication
requires the authenticated app-owned runtime attachment above. The nonempty
server inventory gate remains closed.

## Host provisioning

Standalone provisioning accepts a user-owned, regular `0600` JSON configuration
file and optional `--parent-lifeline` switch with an anonymous read-only pipe on
stdin. This revocation-only pipe carries no commands or secrets. Native Settings
uses `--app-control` with the authenticated inherited socket on stdin instead.
For either lifeline, EOF, unexpected data or IO errors stop the helper and
cancel consent/backends, reap local children, and remove its socket state. `MCPParentLifelineTests` covers
real writer-process SIGKILL, sticky EOF/data refusal and invalid descriptor kinds;
`native_host_smoke.py` additionally checks executable EOF/startup/cleanup paths on
macOS (not successful signed auth or native consent).

Configuration must come from the trusted app supervisor, never a coglet or MCP
server. Config fields are decoded by `HostConfiguration` in `main.swift`.
The host supplies a new run directory below an existing user-owned private
`0700` parent, a durable ledger directory, one bound coglet, approved operation
grants, runtime UID, Apple Team ID and runtime signing identifier. The helper
loads `mcp.catalog.v1.json` and its `.sha256` pin from `Contents/Resources`
(resolved from the helper executable at `Contents/Helpers/SoftmaxMCPHost`, never
`Softmax.app/Resources` and never via `Bundle.main` for an unbundled tool). It
creates `mcp.sock` (`0600`) and a fresh 32-byte bearer. Standalone startup writes
`mcp.token` (`0600`), while app-owned startup returns the bearer through its
inherited socket. The runtime sends the bearer before the first length-prefixed
deterministic CBOR frame.
The host checks the kernel peer UID, the Apple Team and runtime signing
identifier through Security.framework's full-audit-token guest lookup, and the
runtime's Hardened Runtime and entitlement policy. Darwin's `LOCAL_PEERTOKEN`
can resolve a stale PID, so the token alone cannot establish socket ownership.
Before reading any bearer bytes and again after receiving the complete bearer,
the host uses bounded libproc descriptor inspection to require the process to
hold the exact reciprocal Unix stream. After each ownership check the host
rereads and compares all eight words of the original audit token. Inaccessible,
redacted, incomplete, or inconsistent evidence fails closed before Surface
admission.

These checks observe descriptor possession at the time of validation. They
cannot establish exclusive possession, identify which holder wrote the bearer,
or track ownership after admission. The fixed trusted signed runtime must keep
its endpoint under its control and must never transfer it, or allow a duplicate
or inherited copy to reach untrusted code. The accepted descriptor is marked
close-on-exec and nonblocking immediately after accept. Darwin does not apply
close-on-exec atomically with accept.

`SocketPeerTests` runs the production C check against real Unix sockets. The
macOS fixture covers reciprocal ownership, wrong PID, closed peer, and an
inherited endpoint retained by a different process after the original owner
closes its copy. The Linux fixture verifies fail-closed behavior with a live
connected peer.
No credentials travel in adapter hello or guest arguments. The bearer preface is
incremental/nonblocking with a one-second absolute monotonic deadline; partial
bytes do not extend that deadline or suspend the AppKit/control loop.

`pins` are host-reviewed `(server, tool, schemaSHA256, effect)` entries, with
`schemaJSON` containing the reviewed schema. Schema digests cover compact
sorted-key JSON with unescaped slashes. Discovery cannot install or modify pins;
unknown and schema-changed tools fail closed. Server `readOnlyHint` and other
classification annotations carry no authority. Writes always require person
consent per invocation, with no kernel approval or guest waiver. Changed/removed
tool schemas revoke outstanding per-tool authority through concrete backend
admission (including calls paused in lease IO/stdio slot acquisition) and dismiss
pending consent. Restoring a previous schema cannot revive earlier authority;
unchanged tools retain theirs.

The closed numeric schema profile restores lexical number tokens as exact
`NSDecimalNumber` values before validation, rejecting tokens whose decimal
value cannot be preserved. Integer membership and nested enum/const/uniqueItems
equality never use Double rounding. Decimal arithmetic that loses precision also
fails closed; this can
reject otherwise valid JSON numbers outside the host's exact numeric profile
rather than validate rounded values and forward different original bytes.

`localServers` pins absolute executable paths, explicit arguments and binary
hashes, with an explicit-only environment. Treat that environment as NON-SECRET
configuration. `artifacts` pins every reviewed script/config file as
`{"path":"/absolute/file","sha256":"<64 lowercase hex>"}`; these file bytes also
participate in restart fingerprints. The trusted provisioner must enumerate all
code/config dependencies: the helper does not infer interpreter imports, package
manager downloads, or dynamic module loading from argv. Do not provision mutable
package-runner commands. The executable host additionally validates each configured
executable/artifact with a descriptor-relative, no-symlink walk: every component
must be root-owned, not group/other-writable, have an empty/deny-only ACL, deny
write access to this unprivileged host, and reside on the mounted APFS boot
System/Data volumes. Mutable aliases, user-owned files (even mode `0555`), ACL
ALLOW entries (including metadata/security grants) and user-controlled mounts are
refused before any secret leasing. Path separators/comparisons use UTF-8 bytes,
not Swift grapheme/equivalence rules. Root/administrator modifications remain a
trusted boundary. This is not a provisioning installer or server approval.
The app applies the same descriptor/ACL/boot-volume checks to its entire helper,
runtime and resource bundle before code-signature validation. Sealed framework
symlinks are allowed only when their physical targets remain inside that bundle
by byte-exact containment. Enumeration failures, missing targets and unsupported
inode types fail closed. A signed bundle on a user-controlled volume or with an
ACL granting metadata/security authority is not immutable.

The reusable supervisor library itself still has path-based hash-to-exec
admission; its portable fixtures do not establish immutable inventory trust.
The dedicated executable's stricter startup check must not be bypassed when
connecting a real inventory.

The public `LocalStdioSupervisor` now always launches through the system
`/usr/bin/sandbox-exec` on macOS, with a fixed deny-default Seatbelt profile.
Only the pinned executable and artifacts can be read, alongside protected system
libraries and device randomness. Artifacts do not receive executable-mapping
permission. Filesystem writes/renames, network connections (including private
Unix sockets), subprocesses and signals to other processes are not granted.
`/` is readable as a directory for libSystem initialization, not as a subtree.
Physical paths are resolved with `realpath` before supplying literal SBPL
parameters; arguments and path text never become profile source. Profile/startup
failure never falls back to unconfined execution. Off macOS this production path
fails closed. Portable lifecycle fixtures explicitly use an internal test-only
unconfined initializer unavailable to the executable target.

Child spawn also resets the bootstrap special port and all ordinary/crash/corpse
exception-handler ports using native spawn attributes. File-descriptor CLOEXEC
alone does not revoke Mach send rights. Registered Mach ports have no public
spawn reset attribute: the dedicated helper permanently drops that inherited
table at startup, and every concrete spawn refuses a nonempty table rather than
temporarily mutating a multithreaded host. Native tests install actual parent
exception/registered send rights and require positive ordinary-exec controls,
explicit unsafe-inheritance refusal, and successful confined calls with empty
child tables. The test host mirrors the dedicated helper's one-time preparation.
These measures do not claim a general audit of every host/Mach capability.

This confinement is deliberately resource-free: it does not yet support local
servers needing network, user-file access, mutable imports or subprocesses. It
also does not make hash-to-exec admission atomic. The app's nonempty-inventory
gate remains closed pending immutable provisioning, resource-grant review and
product-level integration; passing sandbox fixtures are not permission to enable
arbitrary commands.

`localSecretServers` names local servers requiring a vault lease;
secret environment values are injected in memory only, scrubbed, and the process
is killed after that request rather than outliving its lease.

The supported JSON Schema profile is intentionally closed. Unsupported assertion
keywords and external `$ref`s reject manifest installation, rather than silently
loosening validation. See `MCPJSONSchema.supported` for the exact profile.

## Signed credential deployment authority

Before any Keychain lookup, credentialed operation requires
`Contents/Resources/mcp-deployment.v1.json` inside the administrator-installed,
immutable app seal. MCP admission also requires Hardened Runtime with a closed
entitlement profile: no helper/runtime entitlements and only the reviewed app
identity/audio/network entitlements. Debug task access, DYLD environment overrides,
disabled library validation, JIT and unsigned executable-memory exceptions are
refused, including unknown entitlement keys. Prelaunch checks inspect every
universal Mach-O slice, not just the host architecture; the actual audit-token-
bound peer is checked again before its bearer handshake. Development signing
also enables Hardened Runtime. These checks do not turn ad-hoc signatures into
trusted Apple identities or replace immutable installation/signature checks.
The helper validates the running image's Apple Team and
`SoftmaxMCPHost` identifier, then the enclosing `com.softmax.app` signature
(strict, all architectures, nested code) against that Team. Its configured peer
must use the same Team and `cogletd` identifier. Caller-owned launch JSON is not
credential authority, even with mode `0600`.

Deployment JSON has `version: 1`, `leaseEndpoint` (HTTPS, no userinfo/query/fragment),
`keychainAccount`, `managedServers`, and `localSecretServers`. The Keychain service
is fixed to `com.softmax.mcp.node`. Each managed entry contains `selection`
(`id`, `allowedHosts`) plus the complete reviewed `pins` array. Each local secret
entry contains the complete `LocalServerConfiguration` as `configuration` and
its reviewed `pins`. Local command bytes (including arguments, environment,
artifacts and executable hash) must match the signed values, not merely Swift's
Unicode-equivalent string comparison. Credentialed tool pins and local commands
are then installed from the signed manifest, not from caller objects. Tool/server
names use bounded printable ASCII and structured pair keys; control characters,
NUL-delimited namespace collisions and Unicode aliases are refused.

No deployment file or credentials ship by default. A deployment owner must add
this nonsecret resource before sealing/signing the app, provision the dedicated
node credential separately in Keychain, and qualify the hub endpoint. This does
not enable the app's closed local inventory gate, supply a configuration UI,
provision credentials, or qualify a live signed deployment. The native copied-
helper smoke checks refusal only; credential lookup ordering is separately
exercised through the executable's shared authorization/loader boundary with an
instrumented loader and a positive control.

## Lease service integration contract

`leaseEndpoint` is an HTTPS, host-provisioned hub adapter endpoint. It is NOT a
Composio public REST URL. Authentication comes from the generic-password item
identified by `keychainService` and `keychainAccount`, read without prompting.
The node authentication credential is registered for redaction before use. The
executable resolves keychain IPC once during startup, before starting the adapter
control loop. Per-lease authentication closures only return that in-memory value
under cancellation admission; they must not perform blocking IO. Rotate this node
credential by restarting the app-owned helper.

Managed session request:

```
{"adapter":"SoftmaxMCPHost","server":"gmail","account":"work"}
```

`account` is omitted only for metadata/discovery. The response is a short-lived
session configuration:

```
{"endpoint":"https://<approved-composio-host>/...",
 "headers":{"Authorization":"Bearer <short-lived-session>"},
 "expiresUnixSeconds":1234567890,
 "accounts":[{"id":"work","label":"Work"}],
 "secrets":["<short-lived-session>"],
 "selectedAccount":"work"}
```

The service MUST mint a direct-tools Composio MCP session restricted to the
requested toolkit, reviewed tools and selected connected account. A selected
account must be echoed in `selectedAccount`; the helper rejects a mismatch.
No invented MCP `_meta` account field is sent. Account selection is a session
restriction, not an argument the provider might ignore. Session lifetime is at
most 900 seconds, and endpoints must match `managedServers[].allowedHosts`.
The service owns OAuth refresh tokens; the helper receives no SaaS refresh token.
Do not confuse this contract with the public Composio SDK's exported
`session.mcp.headers`: current vendor documentation says those headers contain the
project/user API key used to create the session, NOT a newly minted short-lived
credential. A local expiry timestamp alone cannot make such a key short-lived.
The hub service must provide genuinely bounded/revocable access (for example via
a hub-owned HTTPS gateway retaining the vendor key), not relabel an API key as a
session token. The hub implementation is in
[`crates/coglet-hub/src/mcp_gateway`](../../../crates/coglet-hub/src/mcp_gateway/README.md)
with the explicit `coglet-mcp-gateway` executable. It is not deployed or automatically started;
TLS termination, real account/tool policy, enrollment and live Composio qualification remain required.

## Managed MCP transport

The client negotiates MCP `initialize` (2025-06-18, also accepting 2025-03-26),
sends `notifications/initialized`, captures and scrubs `Mcp-Session-Id`, then
replays it with `MCP-Protocol-Version`. Stateless sessions are supported. Bodies
are bounded while streaming, including SSE notifications and unmatched responses;
the client stops reading when its matching response arrives. One overall deadline
covers leasing, initialization and the call, capped by lease expiry. HTTP redirects
are never followed. A 404 invalidates the MCP session: only `tools/list` may
re-initialize once automatically; `tools/call` is never retried. Stop drops local
session custody and cancels admitted tasks without network teardown requests.

There is no GET event listener or event-id reconnection/replay. This client
advertises no sampling/elicitation capabilities; a deployment requiring those
must deny unsupported requests rather than relax native person consent.

Local secret request adds `"kind":"local_stdio"` and returns
`{"environment":{"VAR":"<leased-value>"},"expiresUnixSeconds":1234567890}`.
Both variants are bounded to 65,536 response bytes. The local secret service
chooses permitted secret IDs from its own server policy, not guest input.

The hub implementation of this lease endpoint is not supplied by this directory.
Do not claim managed integrations are connected until an actual endpoint and
keychain node authentication have been provisioned and a discovery succeeds.
Failures retain non-secret account metadata as `unreachable`, not disconnected.

## Code acceptance versus deployment qualification

S4b code acceptance requires more than portable policy tests:

- Verify the app-owned surface-service runtime attachment with the actual installed
  binding, finite native-approved grants, PID custody and revocable publication.
- Exercise the macOS-only executable, audit-token/Team ID/token refusal paths,
  native confirmation cancellation, and the bundled helper through native CI.
- Exercise protocol grants, catalog-changed events and durable receipts over the
  private socket, including expiry, disable and stop/dispatch interleavings.
- Obtain independent exact-head security review, required green CI and the main
  merge queue. Passing component tests does not waive missing production wiring.

Deployment qualification is separate; none of the following is claimed by a
code-PR test result:

- Local server admission remains fail-closed: no immutable dependency closure has
  been qualified and no server inventory ships. Keep nonempty inventory blocked
  until executable/dependency/resource trust is actually established.
- Provision reviewed managed manifests in signed resources, the hub HTTPS lease
  deployment and enrollment/Keychain credentials before advertising live managed
  accounts. Verify initialization/session behavior against a real Composio
  direct-tools session; fake-provider tests are not live compatibility evidence.
- Produce the nested-signed/notarized universal app, clean-Mac installation and
  Sparkle upgrade proofs in the architecture's S5 release lane, followed by the
  separately sequenced ADR-0049 real-Mac physical acceptance card.

These boundaries follow the [slice proof matrix](../../../docs/design/softmax-mac-companion-architecture.md#4-vertical-slice-roadmap-and-acceptance-gates)
and the [staged implementation plan](../../../docs/plans/2026-12-01-unified-north-star-2week-plan.md#3-2026-12-04-staged-parallelization-calendar-2026-12-16-deferral-lifted).
A completed code PR must remain honest about unconfigured managed deployments and
unqualified local inventory; neither implies an authorization or deployment waiver.
