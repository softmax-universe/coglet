# ADR-0080: One display record for applications, games and pages

- Status: Proposed (implementation submitted for review)
- Date: 2026-12-29
- Supersedes / superseded by: Replaces the split display frames of
  [ADR-0079](0079-web-pages-in-presence.md) only for conversation v9.

## Context

A foreground application identifies a routing context, not necessarily the place
shown to the person: several web pages share a browser. Application and game
names must not be a product catalog embedded in the router.

## Decision

Conversation v9 publishes `place_presence`: one snapshot containing `revision`,
`places` and `pending_updates`. Each place has `id`, nullable `device`,
`attribution` (`reported`, `inferred`, `unknown`), `name`, nullable inline PNG
`icon`, `coglets`, and `in_front`. Applications and games use identical records.
Local registration accepts optional `place: {name, icon}`; the registering
adapter supplies those display claims. Older registrations use generic domain
initials/title casing, without recognizing any particular game. Icons are
optional, bounded PNG data, never addresses to fetch. Display claims confer no
rights. No Mac application implementation is changed here.

For a local registration, the record ID is `app:<domain>`, the device is the
registered runtime, and coglets contains the existing domain coglet. Registered
places remain listed until disconnect, but none is in front without an attached
Face. Matching foreground bundles selects a native routing domain as before.
A qualifying page is instead the foreground display record, while the native
browser remains the routing context. The page origin is its memory-only ID;
its device attribution is always **inferred**, never proof. Empty coglets means
that this source supplied no coglet identity; the router must not invent one.
There is at most one foreground display record. An unrecognized application
continues to fall back to the registered computer context.

The inference and listener lifecycle of ADR-0079 are unchanged, including its
**browser collection implementation hold**. This change neither enables a
collector nor claims working end-to-end website display. No new collection,
network disclosure, listener or account scope is authorized. Page records,
names, icons, origins and hashes bypass durable membership, audit, receipts,
logs and outbox. They live only in current display memory; browser switch,
stream loss, detach and replacement forget them. Reattachment needs a fresh
foreground observation. Do not put the display projection into the persistent
cohort or presence store.

## Versioned contract and compatibility

The normative wire details are in [the place display contract](../../spec/place-presence.md).
A v9 session receives `place_presence` rather than `presence_update` plus
`site_presence`. Pending bubbles remain in the same snapshot. Versions 1–8
retain their existing frames and negotiation; v8 keeps the site frame and
versions below v8 never receive it. Old routers reject the new optional local
registration field, so updated adapters must retry registration without that
field on registration rejection (never retry a successfully registered live
connection). Old adapters send no field and continue to work on a new router.
The Mac application should adopt v9 only after this format lands on main;
until then its current protocol is unchanged. Consumer work belongs to the
Mac application lane, not this PR.

## Relation to existing architecture

- [ADR-0036](0036-distributed-cogent-and-presence.md): a display place describes
  where coglets are represented; it is not a new centre or attention authority.
- [ADR-0045](0045-presence-attention-router-wire.md): durable membership,
  revisions, grants, holds and check-ins remain unchanged. Inferred pages do
  not become members. A display revision can remain equal while page facts
  change, as in v8; ordered stream delivery supplies display order.
- [ADR-0072](0072-one-active-face-per-place.md): its arbitration place is a
  computer. These application/page records do not arbitrate or rank faces and
  cannot hide another face or claim device ownership.
- [ADR-0077](0077-detached-mission-admission-receipt.md): concerns detached work
  admission, not website presence. No admission receipt or cancellation rule
  changes; a place is never evidence that work was accepted.

## Consequences

The router no longer recognizes individual games in its presence projection.
Display metadata can evolve independently of routing. Native adapters and the
Mac consumer can ship independently with fallback; page display still requires
the separately reviewed privacy-safe collection work held by ADR-0079.
