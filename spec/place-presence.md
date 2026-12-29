# Conversation v9: place display

Private conversation ALPN stays `softmax/conversation/1`. Offer `[1,3,4,5,6,7,8,9]`,
select the highest common version. The offer stays within older peers' eight-entry
Hello bound; new clients on v2-only routers fall back to text v1, v3+ retain their best version.
Servers support all nine versions, preserving v2 for older clients. No new frame is sent below v9. Native local
socket registration remains `kind: register`; an optional `place` object has
`name` (1–64 graphic/space characters) and `icon` (null or inline base64 PNG,
at most 8 KiB decoded, dimensions 1–128). Omission uses a generic domain label.
Older routers reject unknown fields: a new adapter falls back to registration
without `place` on rejection. It must not double-register after success.

## Snapshot

```json
{"type":"place_presence","revision":7,"places":[{"id":"app:editor","device":null,"attribution":"unknown","name":"Editor","icon":null,"coglets":[],"in_front":false}],"pending_updates":[]}
```

Each record is closed: ID 1–512 UTF-8 bytes, no control characters; nullable
device is an EndpointId; attribution is `reported`, `inferred` or `unknown`.
Reported/inferred require a device. Name is 1–64 graphic/space characters.
Icon is null or inline base64, at most 10,924 characters. Coglets is at most 16
`coglet:<64 hexadecimal digits>` identifiers. `in_front` is a boolean. At most
33 records: 32 local registrations plus one current page. Application and game
records have exactly the same shape. A page uses its origin as ID, no invented
coglet identity, and inferred attribution. Web facts are memory-only and never
logged, persisted or hashed into durable identifiers.

`pending_updates` retains v6 meanings, bounds and item IDs, at most 32 domains.
The router bounds aggregate inline icons to 64 KiB encoded, omitting optional
icons that do not fit. This snapshot uses the existing high-bit framing with
at most 192 KiB JSON (as image turns do in v7); the parser accepts this marker
only for image turns and place snapshots. If optional unread item text would
exceed that bound, the router omits items but retains counts/domain badges.
Ordinary legacy frames retain 16 KiB; their bytes/meanings are unchanged.

On attach and change the router sends the current snapshot to v9. It sends
neither legacy display frame on that session. Versions 3–7 retain
`presence_update`, v8 retains that and `site_presence`; versions 1–2 retain
no app display frames. Nothing changes foreground reporting or pinned routing.
`revision` remains the durable presence revision, not a display sequence; page
changes can share it. Stream ordering defines display order. Forget all page
facts on detach/replacement or source loss. No replay of page history.

This contract refines [ADR-0080](../docs/adr/0080-one-place-display-record.md)
and does not lift ADR-0079's browser collection hold.
