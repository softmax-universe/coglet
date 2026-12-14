# Host relay boundary

`Boundary` validates and maps the frozen AIDE 1.0.0 contract; `transport::Relay`
is a single outbound-only backend WebSocket. The trusted host supplies frontend,
session, scope, target and allowed method sets. Wire content cannot create grants.
The host must authenticate/enroll the host-configured `surface:<node-id>` source using existing
Router policy before calling `RouterEvent::admit` with its trusted target/offset.
No Wasm guest, subprocess, inbound listener or new Router wire protocol is added.

Outbound actions are send_message -> chat.message, ask_user ->
clarification.request, display_view -> surface.act and work_record -> state.changed.
Unsupported methods fail closed; the host owns application state and supplies
correlated Respond/Reject actions for admitted requests. Responses are validated
against the originating method, session/resource/object identity and schema. This is not a complete AIDE workspace server.
Reconnect is explicit, not automatic; restore the host's admitted sequence and
Router offset, re-fetch state, and never retry an ambiguous action automatically.

The schema is contract data, not vendored code. It is the minified JSON from
softmax-universe/softmax commit 5e1caf0d684aed59320fa25aa75010c8cbc173b0,
workspaces/web/docs/public/static/aide/1.0.0/asyncapi.json, pinned by SHA-256
in contract.rs. The published URL was removed upstream after AIDE 2 shipped.
All refs are local, and jsonschema HTTP/file resolvers are disabled at compile time.

The frozen fixture contains binding, chat, work-read, work-upsert, question, view
and frontend-close frames. `replay` is synchronous pure mapping: it uses no clock,
RNG, resolver, async runtime or socket. Run the compiled replay test under a
network-denying test runner to verify offline execution; the mock relay test alone
needs loopback. No live service or secret is required by any acceptance test.
