# Sole-Store receiver publication composition

Required invariant: the original receiver identity and retained WAL provenance
must intersect current Store source ownership and the complete dependency
audience while the existing Store writer spans each physical transport poll.
A returned `memory_publication` observation or `memory_materialize` result is
not that fence. Neither API changes its contract.

The trusted embedding uses `DeviceHandler::new_with_receiver_publication_authority`
or `new_with_databases_and_publication_authority` to bind BEFORE recovery starts. Supply
`coglet_hub::memory_boundary::receiver_publication::StoreReceiverPublicationAuthority`
with the existing `Arc<Mutex<Store>>`, the trusted Authority clock, and immutable
reviewed mappings from exact `(surface source, event kind, ownership epoch,
export revision)` tuples to already provisioned `SourceBinding`s. A mapping is
configuration, not evidence that the source exists or an audience grant. Never
construct it from guest or RPC provenance. Use the same Store database as the
original receiver Authority; no second owner database or entry provider is
created. All declarations remain behind `private-ownership-foundation`.

At every original receiver publication boundary, including no-I/O revalidation
while flow-credit Pending or waiting for FIN acknowledgement:

1. The adapter takes the existing Store mutex and SQLite IMMEDIATE writer.
   It checks original peer/device/target/method, exact actor/ticket and pinned
   grant/delegation generations. A receipt intersects its original method AND
   lookup method. It checks current unfenced Store source bindings and Query
   audience grants over the entire cumulative Store dependency union.
2. With this writer retained, the original receiver checks its existing manage
   paths, healthy WAL, current runtime ownership/actor/epochs/revisions and exact
   captured invocation stamps. Unknown or unmapped private stamps refuse.
3. Immediately before the one physical poll, an SQL-free callback compares those
   stamps to the reviewed bindings and resamples trusted monotonic expiry bounds.
   The receiver retains its own WAL and per-target custody through that poll.
   No Store/Authority reentry, await, guest, RPC or cached lease is introduced.
4. All locks return on Ready, Pending and errors. The existing transport monitor
   repeats this same composition during Pending/FIN waits and resets on refusal.
   A Store revoke is periodically detected, not a synchronous revoke-and-drain
   promise. Bytes already accepted by QUIC cannot be recalled.

The initial Store clock high-water commits before publication. Later samples,
including Pending/error observations, are retained on return. Clock persistence
failure poisons this adapter's subsequent calls; it never relabels accepted
bytes as unadmitted or authorizes a resend. Treat such storage failure as a host
failure requiring operator recovery, not permission to reconstruct an adapter
and retry with an older clock.

Suggested mechanism: use the normal `ReceiverDatabase` guest path with its
publication-aware constructor. The lower builder only accepts an unshared offline-recovery handler. Do not bind
`StoreEntryAuthority` as a second DB entry provider, remove the database-service
refusal, use peering's returned route observation as a transport lease, or
perform transport I/O inside a memory materialization callback.

Named regression coverage:

- `memory_boundary::receiver_publication::tests::*`: exact mappings, full-union
  audience and source fences, receiver/receipt intersection, writer retention,
  fresh Pending samples and clock failure/expiry/rollback/reopen controls.
- `sole_store_non_speech_read_and_tail_complete_original_fin`: pinned synthetic
  mail.snapshot adapter ingress and MockEngine WAL history, actual authenticated
  encrypted receiver read and nonempty tail, normal terminal/FIN completion.
- `sole_store_audience_revoke_during_actual_pending_resets_without_poll`: actual
  transport Pending, independently committed Store audience revoke, reset with
  no resumed physical poll.
- `sole_store_held_tail_cursor_cannot_publish_after_audience_revoke`: original
  receiver terminal cursor held before publication; current Store revoke refuses
  all bytes and does not acknowledge completion.
- `sole_store_public_wal_tail_retains_audience_guard`: even empty WAL stamps
  retain the current full Store dependency audience until terminal publication.
- `sole_store_audience_revoke_during_observed_fin_wait`: terminal frame and EOF
  observed on the pinned proxy path, actual reverse drops and retained stream;
  Store revocation is detected without another physical poll or successful ACK.

These are generic composition tests, not product payload/native-guest acceptance.
Baby Bear's separately reviewed native-tail source
`5d267f2a5b7a9a06816319ddb17f0b45b97c3361` and immutable evidence
`c05d3d1b3edfab7b426a893c8d6a6640d175273d` remain credited only for their documented
scope. The consuming product must retain its original schemas, ownership,
source/provenance, DB/WAL and actual native receiver qualification. Native
defaults, private production inputs/serving, migrations and cutover stay disabled.
