# Active-face arbitration v1 (proposed, not implemented)

This is the shared contract for the connected amendment to
[ADR-0072](../docs/adr/0072-one-active-face-per-place.md). It freezes the proposed
names and compatibility cases for review; it does not advertise support or
change any running implementation. Server implementation comes first, consumers
second. Existing clients and servers continue unchanged until then.

## Scope and identity

A place in v1 is one computer, not a network, room, account or browser profile.
Arbitration changes only which face draws, listens to the talk key and speaks.
It grants no tool access, execution, microphone access, conversation sharing,
page reporting or provider disclosure. Hidden is not unavailable.

The server's election key is `(Principal, peer_key)`. `Principal` is the exact
authenticated principal variant and identifier, not a client-supplied owner name.
A user principal and an anonymous web-session principal are not interchangeable.
`peer_key` is an opaque, random, account-scoped computer binding, exactly 32
lowercase hexadecimal characters. It is NOT an IP address, the peer address used
for rate limiting, a hardware identifier, a fingerprint, or an authentication
secret. Possessing its text alone proves nothing.

Enrollment must independently authenticate that this principal and connection
may use that binding and face kind. The registration name, runtime path,
`compute_mode`, namespace, origin and claimed kind alone cannot prove this.
A web page cannot register as `mac_app` or `extension` merely by saying so.
Existing transport admission, path coverage and session expiry checks all remain.
Only members of the same verified binding may receive its winner; never return
a list of other computers or principals. No ownership is inferred from `here`,
network address, `visible`, `focused`, `focused_ms`, browser family, platform,
foreground-app timing, site name or icon.

**Reserved boundary:** this contract does not establish computer enrollment,
principal linking, cross-profile pairing, or kind attestation. Those need a
separately reviewed identity/privacy design and any required owner approval.
Until such a binding exists, refuse participation with `binding_required`; do
not manufacture a binding from page reports or enable a metadata collector.
No credential, pairing token or hardware identifier is introduced here.

## Negotiation without breaking old registration

The initial `register` remains byte-for-byte compatible in shape: `type`, optional
`name`, `compute_mode`, and `namespaces`. In particular, do not add `peer_key`,
`mac_app`, or `face_arbitration` to it. Prior servers reject unknown fields.

A supporting server includes the exact string `face-arbitration-v1` in the
existing `registered.features` array. Absence (including missing `features`)
means unsupported. Only after receiving that feature on the current connection
may a new client send `face_join`. Old clients send nothing and receive no new
frames. Features are capability announcements, not authorization.

All new messages below are JSON text frames on the existing authenticated
runtime socket or runtime event-stream/post transport. They are not additions
to `/v1/runtimes/pages` or `page_reporting`. Each object is closed (no unknown
fields); enum values are closed. Existing transport size, rate and auth limits
remain. Send at most one join per connection; a second join is a protocol error.

| Direction / type | Exact fields besides `type` |
|---|---|
| client `face_join` | `peer_key`: binding string; `face_kind`: `mac_app`, `extension`, or `web` |
| server `face_joined` | `generation`: opaque 32-lowercase-hex string |
| server `face_refused` | `code`: `binding_required`, `kind_not_allowed`, or `limit` |
| client `face_poll` | `generation`: joined generation; `request`: positive integer |
| server `face_state` | `generation`, `request`: echo poll; `revision`: positive integer; `winner_generation`: generation or null; `winner_kind`: kind or null; `lease_ms`: 0 or 15000 |
| client `face_leave` | `generation`: joined generation |

`face_arbitration` is NOT a field. `mac_app` is a `face_kind`/`winner_kind`
value, never a boolean. No owner, focus, URL, title, icon, network or device
metadata is carried. Integers are in `1..9007199254740991`; exhaustion closes
participation and requires a fresh join, never wraparound. Generations are
server-issued, unpredictable and never reused. A generation identifies one
connection's participation, not a stable runtime or computer identity.

On join refusal the runtime remains registered and existing operations continue.
No retry by claiming another kind or principal. Unknown protocol version means
local-only operation, not a speculative join sent to an old server. Do not
persist feature support across reconnects or change the legacy register on retry.

## Availability, ordering and handoff

The fixed order is `mac_app > extension > web`; clients never supply a score.
Among equal kinds, the oldest admitted live generation wins; server admission
order is authoritative. Reconnection is a new admission, not resurrection of
an old winner. This tie rule does not select between computers.

A joined participant remains available while its connection is authenticated,
its adapter can provide the face, and it polls at least every five seconds.
Hiding the face, changing tab focus, browsing another site, or leaving the
browser foreground does not end registration. Adapter shutdown, explicit
`face_leave`, auth expiry or transport liveness failure retires it. A participant
without a poll for 15 seconds is retired. Transport heartbeats still apply.
Retirement is terminal for that generation, including late polls or leave frames.

The server serializes elections per binding and assigns increasing `revision`
to every changed winner snapshot, including an interim no-winner snapshot.
`winner_kind` and `winner_generation` are both null or both non-null. An unchanged
snapshot keeps its revision. Poll replies are full snapshots, not deltas.
There is at most one outstanding poll per client; `request` increases strictly
within the generation. No response for another connection, generation, request,
or an older revision may affect rendering. State is ephemeral, not a durable
history of computer use. A server restart discards participation; no old lease
may be replaced until its possible remaining 15 seconds have elapsed.

A winning `face_state` carries `lease_ms: 15000` only when its
`winner_generation` equals the recipient's generation. Every other response has
`lease_ms: 0`, including replies naming another winner. Clients must not treat
`winner_kind` alone as proof that they won. A winning lease expires at the
client monotonic time at which that poll was SENT plus 15000 ms, not at reply
receipt. A reply received after that deadline cannot activate a face. If sleep
or clock continuity makes that deadline uncertain, discard the lease. The
server conservatively reserves that winner until 15000 ms after issuing each
winning reply (or longer if its elapsed clock is uncertain).

When a better participant arrives, or the current winner leaves/disconnects,
stop renewing the old winner. Send no positive lease to the successor until
all possible old leases have expired. During that drain interval reply with
both winner fields null and `lease_ms: 0`; increasing the revision invalidates
old snapshots but does not shorten the server reservation. Do not assume that
sending a revoke or seeing a disconnect means the old face stopped. After the
drain interval grant the best still-live candidate. A delayed old disconnect
must remove only its own generation, never a replacement on the same runtime
name, binding or principal. A client quiesces drawing, talk-key handling and
speech before acting on loss of its lease. No conversation/tool operation is
replayed as part of handoff.

## Consumer and fallback rules

The browser worker negotiates after `registered`, then passes validated face
state to its rendering/input owner. A page's postMessage cannot nominate a
principal, peer binding, native kind or winner. The Mac's face registration
must have its own app-lifetime connection/task: the foreground-browser-gated
page listener is not its lifetime owner. Do not keep that listener open merely
to arbitrate, or use its reports as a computer association service.

A connected, enrolled consumer draws/listens/speaks only with its own unexpired
winning lease AND local availability. A trusted local higher-rank signal is
always a veto; a server result never overrides it. A hidden winner keeps its
rank; the existing person-call behavior still reveals it. Where an extension
cannot draw, it is locally unavailable there; the page may use the existing
local fallback, not claim that a server lease transferred to it.

A valid non-winning snapshot keeps an enrolled connected consumer suppressed;
`lease_ms: 0` is not an instruction to enter fallback. Missing a poll reply for
five seconds ends participation locally: quiesce, close that connection (never
reuse its generation), discard the lease, then enter local fallback. A winner
also quiesces at its lease deadline even if a connection still appears open.

Unsupported server, refused binding, signed-out operation and lost connection
discard connected winner state and use the existing local
app-to-extension-to-page hierarchy. Before the first local answer, the page
draws nothing, as ADR-0072 already requires. No network result is cached as
permission to suppress another face offline. Sign-out retires participation,
clears the principal/binding association in the consumer and does not trigger
silent enrollment under an anonymous identity. Changing account requires a new
verified binding and join; never join identities automatically.

This is deliberately not a claim of partition-proof global exclusion: during
network loss an isolated local fallback cannot know another browser profile's
winner. The existing local hierarchy continues to work offline/signed out;
profiles with no trusted local bridge retain that limitation. Do not solve it
by collecting network/focus metadata or holding a stale server winner forever.
The lease/drain rules prevent overlap among cooperative connected participants;
they do not grant authority over unrelated, legacy or offline faces.

## Compatibility and acceptance matrix

These are required black-box cases for the later server and consumer PRs, not
claims that this documentation PR implements a server or validates a live host.
Use fictional principals, bindings and origins such as `https://example.test`.

| Case | Required observation |
|---|---|
| new client / old server | Legacy register succeeds; absent feature sends no join; local hierarchy works. Adding any new registration field is a negative old-parser case. |
| old client / new server | Existing registration/reply/call/page flows unchanged; no unsolicited face frames. |
| new / new, socket and stream | Feature precedes join; joined precedes poll; exact shapes and closed enums validated; request/revision bounds tested. |
| no authenticated computer binding | `binding_required`, no winner disclosed, runtime continues; no address/focus pairing. |
| spoofed kind or peer | Refused even for a valid same-account session without that binding/kind authority. |
| distinct principal variants, accounts, computers | No cross-election or winner disclosure even with equal peer text; changing focus/IP never changes membership. |
| rank and ties | All six arrival orders elect Mac, then extension, then web after draining; equal kinds use admission order. |
| hidden / foreground change | No registration loss or lower-rank promotion; calls reveal the hidden winning face. |
| disconnect / reconnect | New generation; late old disconnect, leave, poll and state cannot retire/activate the replacement. |
| delayed lease / partition / restart | Client uses poll-send deadline; successor waits old lease upper bound; restart waits drain; expired response never activates. |
| reordered / duplicate state | Wrong request/generation or older revision ignored; malformed null pairing or positive non-winner lease rejected. |
| denied / signed out / offline | Clears connected state; trusted local veto and local hierarchy retained; no new collector, pairing or authority. |
| Mac not browsing / browser worker idle | App registration independent of page stream; lost polling retires only that generation, then drain before handoff. |
| page-reporting privacy | Joining never sends `page_reporting_ready`, opens a page listener, or extends a reporting session. |

Implementations must share these message names and cases, not independently add
registration fields. Any identity/privacy prerequisite remains separately gated.
Land server support and its compatibility proofs before enabling consumers;
keep consumers feature-gated so either version works without the other. No live
activation, deployment, enrollment or release is authorized by this contract.
