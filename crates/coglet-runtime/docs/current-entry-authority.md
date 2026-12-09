# Current Authority at native timer retention and entry

This is a trusted-local Rust embedding seam, not a wire/guest permission or a
private-data policy. It uses the embedding owner's existing Store and original
RuntimeService WAL; there is no new database, receiver or RPC.

## Required invariant

Current exact-target grant, actor/ticket scope, and signed delegation must be
checked under the existing SQL writer before due-timer retention and actual
native entry. Lock order is SQL then coordinator/WAL. Trusted Authority time is
resampled without SQL after coordinator acquisition and immediately before the
WAL write. The entry fence runs after WAMR acquisition, including for a bound
Authority without MCP. SQL and coordinator guards end before guest execution;
there is no SQL across a guest, await, RPC, or provider call.

## Supported composition

1. Retain the existing `Arc<Mutex<coglet_hub::Store>>` and an authenticated
   exact `coglet_hub::memory_boundary::Witness`. Witness construction itself
   does not authenticate the embedding operator or grant a private audience.
2. Construct `coglet_hub::runtime_entry::StoreEntryAuthority::new(store, witness,
   clock)`. The trusted clock returns Authority Unix seconds, not runtime
   logical microseconds. It must return `None` when unavailable.
3. Call `RuntimeService::bind_entry_authority(Arc::new(provider))` before
   `enable_native`. Binding is one-way for that service open: no replacement,
   unbinding, cached grant fallback, or post-native rebinding. Rebind explicitly
   before enabling native on every reopen; this live policy is not WAL state.
4. Use the ordinary service-backed surface pump. Native preparation fences its
   internal timer-retention commit, then actual entry reacquires current SQL
   authority and writes the original unresolved-attempt fence under WAL custody.
5. For timer retention without execution, use
   `RuntimeService::queue_due_timers_current(&service, now)` outside both Store
   and service mutexes. The old `queue_due_timers(&mut self, now)` and direct
   `run_next`/unfenced detached preparation refuse for a bound service rather
   than invert locks or silently bypass the gate.

`Store::with_runtime_entry_authority` also exposes the synchronous exact-target
writer boundary for an embedding-owned `RuntimeEntryAuthority`. Its callback
must recheck immediately before effects and must not reenter Store/Authority.
The provider must invoke the callback exactly once and propagate its result;
it must not introduce a fallible post-effect authorization/commit phase. The
Store implementation drops a read-only authorization transaction after the WAL
callback, so there is no new SQL commit after a known guest entry.

A binding is additional to existing manifest, surface epoch, transport,
original source pins/deadlines, managed lifecycle and same-WAL attempt checks.
Expiry crossing the entry WAL commit restores the known-no-guest pre-entry
state under the same guards; failure to restore retains the unknown-attempt
fence. An Authority revoke never consumes a batch or manufactures a guest
journal. An admitted timer remains queued after later entry refusal.

Unbound embeddings preserve their prior behavior. Product-specific ownership,
private retention and disclosure decisions stay with the embedding adapter;
this API neither implements nor qualifies Baby Bear's M5.1 policy by itself.
Managed `manage.step` retains its existing Authority wrapper and does not use
this opt-in native scheduler binding.

## Calibrated ordinary Work composition

The Work binding is separate from the target-only grant. The existing Store must
admit the exact original assignment using `work_executor_admit` and authentic
`WorkExecutionEvidence`; the receiver and Store retain immutable event/mapping
custody before native execution. Never change the nested origin deadline or
rebase a runtime epoch. The guest projection supplies the executor-local cutoff.
`StoreEntryAuthority` rechecks assigned/attempted, the original body/correlation,
ordinary-only route, current Witness and peering disclosure at each native join.
The guest runs outside SQL and coordinator locks; returned memory writes require
the same current binding before reconciliation. Direct/generic execution refuses.

Use `work_executor_complete_calibrated` for the real receiver's committed result,
then a separate `LiveDriver::for_calibrated_receiver` for report transmission. Its
actual encrypted transport polls retain Store and receiver custody and verify the
original calibration session and cutoff on every poll, including after Pending.
Generic completion adapters and generic report polls cannot borrow this binding.
A reopened receiver has no live calibration authority: rebinding a target grant
never resumes, retranslates, or reexecutes a retained uncertain assignment.

This implementation currently admits only synchronous remember/recall inputs.
Ask/provider, inbox continuations and timers remain denied, not implicitly
qualified by the memory route. No installed daemon/helper startup configuration
is changed by these library seams. Run `python3 scripts/ci/work_execution.py` for
the explicit compiled guest + real Store/native + encrypted clock calibration
qualification. Its lower report socket probe is not installed product rollout or
physical media qualification. The ordinary required CI and independent review
remain separate landing gates.

## Requirement-to-test matrix

Run `cargo test --locked -p coglet-runtime --features native-engine --test
runtime_entry_authority` and the runtime library's `entry_authority` tests.

| Requirement | Named test |
| --- | --- |
| Exact target, current generation, exclusive expiry, rollback, revoke | `store_entry_exact_target_generations_expiry_and_sql_free_recheck` |
| Refused timer leaves original WAL byte-identical; direct bypass refuses | `current_timer_retention_refuses_revoke_without_wal_or_source_sequence_change` |
| Revoke after durable timer preparation, before native entry | `native_entry_rechecks_current_store_after_timer_preparation` |
| No-MCP Store binding checked after a real WAMR lock wait, positive and revoke, reopened original WAL | `native_store_authority_waiting_for_wamr_is_not_an_entry_lease` |
| Actual compiled Wasm, nonzero compute, timer consumption and original-WAL reopen | `native_entry_current_store_positive_compiled_wasm_and_reopen` |
| SQL and coordinator available inside the engine, independent writer succeeds | `entry_authority_releases_sql_and_wal_before_engine` (deterministic Engine probe) |
| Expiry crossing WAL commit restores known-no-guest state | `entry_authority_expiry_during_wal_commit_restores_known_no_guest` (injected clock/commit seam) |
| Late startup binding cannot reuse an earlier unbound snapshot | `entry_authority_stale_unbound_capture_cannot_bypass_new_binding` |

The integration target links normal runtime/Store libraries and actually runs
WAMR. The separately labeled Engine/clock probes are not compiled-guest proof.
These are bounded Linux/macOS source tests, not physical BB, iOS suspend,
privacy-policy, soak, backfill, or product rollout qualification.
