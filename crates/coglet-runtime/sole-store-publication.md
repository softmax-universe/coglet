# Sole-Store receiver publication composition
Required invariant: original receiver identity and retained WAL provenance intersect
current Store ownership and the complete dependency audience, with the existing
Store writer spanning every physical transport poll. Neither `memory_publication`
nor `memory_materialize` returns that fence; their contracts remain unchanged.

Trusted embedding binds `StoreReceiverPublicationAuthority` using
`DeviceHandler::new_with_receiver_publication_authority` or
`new_with_databases_and_publication_authority` BEFORE recovery starts. Supply the
existing `Arc<Mutex<Store>>`, trusted Authority clock, and immutable reviewed exact
`(surface source, event kind, ownership epoch, export revision)` -> `SourceBinding`
mappings. Configuration is not evidence or an audience grant; never derive it from
guest/RPC provenance. Use the original receiver Authority database, not a second
owner database. Everything remains behind `private-ownership-foundation`.

Each publication, including no-I/O flow-credit Pending and FIN-ack revalidation:
1. Takes the existing Store mutex and IMMEDIATE writer; checks peer/device/target,
   method, actor/ticket, pinned grant/delegation generations, current unfenced source
   bindings and Query audience over the full cumulative dependency union. Receipts
   intersect original and lookup methods, including inbox/pause/cancel/actions.
   Retired code-push receipts are unsupported by this opt-in composition and refuse;
   this does not change the uncomposed retained-storage lookup or reenable push.
2. Retains that writer while the original receiver checks manage paths, healthy WAL,
   runtime ownership/actor/epochs/revisions and exact captured invocation stamps.
3. Immediately before one physical poll, an SQL-free callback checks reviewed
   mappings and resamples trusted monotonic expiry. Unknown private stamps refuse.
   Receiver WAL/per-target custody remains held; no reentry/await/guest/RPC lease.
4. Releases on Ready/Pending/error. Existing transport monitoring repeats the join
   during Pending/FIN and resets on refusal. Revocation is periodically detected,
   not synchronous revoke-and-drain; accepted QUIC bytes cannot be recalled.

Initial clock high-water commits before publication; later Pending/error samples
persist on return. Persistence failure poisons subsequent adapter calls, never
relabels accepted bytes or permits resend. Recover as a host storage failure, not
by reconstructing an adapter with an older clock.

Suggested mechanism: bind before recovery; the lower builder requires an unshared
offline-recovery handler. No second entry provider, DB entry waiver, peering lease
or I/O in materialization callbacks.

Baby Bear native-tail source `5d267f2a5b7a9a06816319ddb17f0b45b97c3361` and evidence
`c05d3d1b3edfab7b426a893c8d6a6640d175273d` retain only their independently reviewed
scope. Product schemas, provenance, DB/WAL and real native receiver qualification
remain required. Native defaults, private production inputs/serving, migrations
and cutover stay disabled; generic tests do not claim product/native acceptance.
