# Connect producer and private browser binding

This supplies callable code, not an activated host or a rollout. The existing
Maker tool names and envelopes remain unchanged. No model, permission, provider,
service configuration, appearance endpoint or person authorization changes.

## Host-local producer

`producer.Producer(private_store, owner, cogent, conversation)` owns a real Maker
and Conversation. All three identity components come from the trusted host after
its existing session/ownership checks. They form a stable private storage namespace;
none comes from model arguments. The store must meet Maker's private directory
checks. Serialize calls on the constructing thread and close at session teardown.
Separate conversation tokens isolate candidates even for the same owner/Cogent.

For an existing authorized Python dispatcher, call
`unregister = producer.register(register_tool)`, where `register_tool(schema,
handler)` installs one existing tool and returns its removal callback. Only
`avatar_make`, `avatar_edit`, `avatar_preview`, `avatar_current` are registered.
Return each handler result exclusively to the same authenticated private
conversation. Unregister before closing. This callback does not grant tools or
establish authentication. It exposes no selection, undo, export or store methods.

A supervisor-managed stdio entry point is also supplied:

```sh
python3 -B skills/avatar-maker/producer.py --store PRIVATE_DIRECTORY \
  --owner OPAQUE_OWNER --cogent IMMUTABLE_ID --conversation TOKEN
```

Its MCP `tools/list` advertises the same four tools; `tools/call` returns the
Conversation envelope (including validated visual previews), not raw Maker data.
Binding flags are supervisor configuration, never model-supplied flags. This is
not an HTTP service or authorization to launch subprocesses from a request.
The default existing `maker.py` entry point remains compatible.

## Browser binding

The actual `web/connect.html` mounts `avatarConversation` only for an account
when the existing account response additionally advertises
`avatar_conversation: true`. Missing/false means the existing browser is unchanged.
That additive field is a capability indication, never authority. The server still
checks every request. A fresh per-frame UUID names the conversation; it grants
nothing. Browser state is cleared before logout, detected session/Cogent switch,
signed-out reload and page teardown. Held or superseded results are discarded.

The private form sends closed make/edit requests to the existing Connect route.
It shows actual compact canvas alternatives, supports follow-up revisions and
explicit current-state refresh; failures are not retried automatically. It does
not parse model prose into actions, send data to a parent window or public logs,
or install a pack. Person buttons stay disabled: there is no independent person
control ingress in this transport. `isTrusted`, cookies and role flags are not
substitutes. Existing authenticated person-only selection remains separate.

## Exact activation prerequisites (not done here)

The conversational host must bind its existing producer interface to this code
under its existing ownership checks and serialize calls/lifetime correctly. The
host's Rust interface is synchronous and in-process: this Python entry point is
not by itself a Rust binding. It needs an explicitly reviewed host-local bridge,
not an arbitrary executable URL or shell invocation. Map validation, quota,
revision and unavailable outcomes without leaking candidate/store details.
Register only on the already authorized model dispatcher and deliver private
results for the same conversation; the browser form does not add an avatar tool
to the existing Cogent's model prompts or grants.

The hosting service must advertise the capability only after the producer and
private delivery are qualified. Existing services do not advertise it today.
Model-originated results still need authenticated, conversation-correlated
private delivery into this consumer; no untrusted DOM/message event is accepted
as that channel. Selection remains refused until an independently authenticated
person-control boundary is identified and separately reviewed. No successful
installed selection/undo or end-to-end installed model conversation is claimed.

Compact color portraits do not render outfits, behavior or native 3D geometry.
These proofs do not qualify a compact-only rollout. Activation, deployment and
full-renderer qualification remain separate authorized work. Merge order is
independent: an old host does not enable this UI, and these files do not change
a host's default refusal behavior.
