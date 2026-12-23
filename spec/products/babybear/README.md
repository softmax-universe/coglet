# Baby Bear people and messaging private ingress v1

These two opt-in artifacts use the existing
[trusted extension catalog](../../../crates/coglet-runtime/trusted-extension-catalog.md)
and [private ingress](../../../crates/coglet-runtime/private-store-ingress.md)
receiver/WAL path. They do not install a deployment or grant authority.

## Frozen mapping

Payload rules are the transitive, unchanged closed IR rules from Baby Bear
`spec/products/babybear/app-identity.json` at
`ed70061f1a53a33a20256c7af399142cf72b7701`, plus the `ring` network added by
[babybear#4129](https://github.com/softmax-universe/babybear/pull/4129). Only
event names and catalog bindings change; the old `babybear.*` names are NOT
private aliases.

| Frozen BB name | Reserved event kind | Schema fragment |
| --- | --- | --- |
| `babybear.people_person_upsert` | `people.person_upsert` | `person-upsert` |
| `babybear.people_node_owner_binding` | `people.node_owner_binding` | `node-owner-binding` |
| `babybear.people_person_forget` | `people.person_forget` | `person-forget` |
| `babybear.messaging_chat_message` | `messaging.chat_message` | `chat-message` |
| `babybear.messaging_chat_send` | `messaging.chat_send` | `chat-send` |
| `babybear.messaging_chat_receipt` | `messaging.chat_receipt` | `chat-receipt` |
| `babybear.messaging_chat_cursor` | `messaging.chat_cursor` | `chat-cursor` |

Schema URIs are exactly
`https://coglet.dev/spec/products/babybear/people.catalog.v1.json#/<fragment>`
for the first three rows, and
`https://coglet.dev/spec/products/babybear/messaging.catalog.v1.json#/<fragment>`
for the remaining four. URIs are identifiers, never fetched. The closed rules
are embedded in [people.catalog.v1.json](people.catalog.v1.json) and
[messaging.catalog.v1.json](messaging.catalog.v1.json); their adjacent `.sha256`
files pin the exact artifact bytes. Entries are `people.store` and
`messaging.store`, respectively. All operations are single-owner events.

The names use the existing two-component `common::capability-name` grammar
(`messaging.chat_message`, not `messaging.chat.message`); no frozen wire-name
grammar is widened.

The frozen messaging network enum already includes `phone` alongside
`discord`, `slack`, `signal`, and `whatsapp`. Phone messages therefore use the
same `messaging.chat_*` kinds with `network: "phone"`; this is not a new dial,
call-control, native phone, edit, or multipart schema. `ring` is the Pebble ring:
its transcripts are ordinary `messaging.chat_message` events with
`network: "ring"`. The ring is input only and has no send adapter, and the record
carries no button press, because the cogent decides where a message goes.
Earlier pins of this catalog refuse `ring`. No unfrozen contact or
roster snapshot payload is invented here: those product extensions must be
separately closed and pinned under `people.*`, never `person.*`. `person.*`
remains the distinct M5.4 private-store namespace.

## Admission and authority

Load each exact artifact using `TrustedExtensionCatalog::from_pinned_bytes`
with its approved pin and compose them with `TrustedExtensionCatalog::compose`.
Bind the authenticated adapter source to its sole target using `SurfaceBinding`,
then call `DeviceHandler::provision_private_owner(target, source, kinds, actors)`
with sorted unique exact kinds. This is absent-only initial owner provisioning,
not ownership transfer. Schema payload IDs, `owner_epoch`, `source_epoch`,
requester IDs, delivery booleans, or an operation named `send`/`forget` are data,
not authentication, delivery receipts, actor grants, or mutation authority.

The receiver requires the current provisioned source/owner/kind binding and
retains its source, owner, ownership epoch and exact kind in the existing WAL
at event admission. All `people.*` and `messaging.*` kinds, including unknown
future kinds such as `messaging.phone.*`, are reserved private: generic enqueue
and `hub.inbox` cannot admit them publicly. Missing catalogs, missing provision,
and feature-off builds fail closed. Existing speech/media and four-store
semantics are unchanged; no authority database or RPC is added.

## Executable qualification and remaining product obligations

`people_messaging_catalog_pins_closed_schemas_and_composes` verifies both exact
pins, composition, valid frozen payloads and malformed/extra-field refusal.
`people_messaging_pinned_receiver_requires_provision_and_retains_wal_provenance`
exercises all seven real catalog payloads over `SurfaceSession::with_service`,
absent provisioning, closed-schema refusal, admission-time provenance and
original-WAL reopen of cumulative step dependencies (foundation enabled).
`people_messaging_unknown_reserved_kinds_cannot_fall_back_public` tests unknown
prefix members. The shared `private_store_*` and hub-inbox regression matrix
also includes every exact new kind, with feature-off refusal, owner/observer/
wrong-kind checks, actor/export fences and recovery metadata negatives.

These are receiver/library tests, not installed-product qualification. BB M5.2
still owns guest/adapter renaming, roster/contacts import, current identity and
requester checks, forget/rebind semantics, authenticated SDK/native links,
provider effects, migration/parity, and receipt-checked cutover/rollback.
Never delete/reseed a WAL to simulate ownership transfer; no static-owner
cutover permission follows from these artifacts.
