# ADR-0049 managed MCP acceptance deployment

Required invariant: only the explicitly selected acceptance RC carries this
nonsecret deployment under the signed outer app seal. Stable releases and other
RCs stay unconfigured. No provider key, node credential, OAuth token, grant, or
runtime state ships in this directory. `scripts/release_deployment.py` selects
this profile only for `softmax-mac-v0.0.1-rc16`, `softmax-mac-v0.0.1-rc17`, and
`softmax-mac-v0.0.1-rc18`; extending the selection requires
a reviewed source change. The normal release script copies the resource before
inside-out signing, notarization, DMG and signed appcast generation. Its
verification.json records the exact resource hash.

The live direct-tools Composio schemas were captured through the actual hub
Rust gateway using the owner-provisioned test account. Pins were canonicalized
and admitted by Darwin MCPDeploymentAuthority, not Python JSON hashing. The
native MCPAdapterTests verify admission, exact gateway host, effects, and schema
pins. This is authority for selection, not automatic activation: native owner
review, the five-minute grant, and separate per-invocation write confirmation
remain unchanged. Local executable servers stay empty/disabled.

The hub gateway restricts the selected Composio account and tools, binds every
call's calendar_id to the dedicated Coglet Acceptance calendar, and additionally
requires an empty attendees list, send_updates="none", create_meeting_room=false,
and exclude_organizer=true on CREATE_EVENT. Other calendars and missing pinned
arguments fail before vendor dispatch. Never use the source deployment as proof
that the hub or a native account is connected.

Suggested mechanism: provision a private hub service with the reviewed gateway,
300-second leases, a durable private session cleanup journal and SHA-256 of a
random 256-bit node credential. Enroll that credential separately into the mini
Keychain service com.softmax.mcp.node/account adr0049-acceptance-mini-v1; keep
plaintext out of argv/logs/files. The tailnet-only HTTPS endpoint is
https://hermes-hub.tail0f4a29.ts.net:8445/v1/mcp/lease. The vendor API key stays on
the broker-wrapped hub process; it is never an app credential. Verify the real
HTTPS lease, initialization, discovery and revoke path before native enablement.

Revocation: disable MCP through native Settings to remove its runtime authority;
remove the enrolled node hash from gateway policy and restart that separate
service to invalidate hub leases. Do not mutate WAL, catalog or grants manually.
Canonical coglet-hub/cogletd and their original-Work recovery barriers are outside
this service's deployment scope and must not be replaced/restarted for it.

This resource is not an attended S4b result. Native connected-account readback,
per-write consent and the parent S1-S5 physical checks remain distinct evidence.

RC17 adds last-observed managed account status to native Coglets Settings. The
signed helper pushes only scrubbed `mcp.accounts` metadata on its authenticated
helper-to-app lifeline after the ordinary readiness packet. It cannot receive
new commands on that channel: post-launch app-to-helper bytes still revoke
custody. Frames are length-bounded, incrementally decoded, and discarded with
the helper/approval generation on disable, fault or expiry. Attachment alone
does not imply connection; Settings starts with checking, then displays the
backend's connected/unreachable/unconfigured observation. This is not evidence
of a successful account-specific tool invocation or permission to write.
