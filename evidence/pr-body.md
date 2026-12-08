## Scope
M3 D2b prerequisite t_6a4dd74bbb254222, following merged authenticated approval #536, based on fresh main617273dd. No ADR0019 qualified status, policy-v0, freeze, new wire/grants or second registry.

Required invariant: original Operator and every retained/restore/installed permission share original boot/epoch/high-water/sticky uncertainty and bounded expiry. Interrupted observations cannot regain authority after reopen, even with failed diagnostics. Actual key use revalidates under existing sole-Store writer after receiver waits, without second-writer callbacks or writer-held receiver I/O. Approval and private-state review remain independent.

Mechanism (implementation choice): scoped OriginalClockSource holds existing promotion_clock_check pending guard for all live callback owners. Serialized OS samples check retained anchor/epoch through autocommit read-only connection. Explicit retirement after callback owners terminate atomically audits final nonregressing sample and clears pending. Drop/crash/fault/failed retirement leave pending. Native probation retains its separate durable writer sampler. No reset/reanchor/fallback.

Native helper uses production source, sharing original custody with prepared successor across cold receiver retirement. Synthetic approval-expiry controls remain labeled. Boot-change fault sampler pinned at acquisition under qualification feature; no callback replacement.

## Exact-head verification
Head 08cbe150d0fce3b07d76ff719ccf0a9c6d7c84b9; 545 added / 42 deleted (587 total), 10 files.
- Source controls: seven exact nonignored tests passed on resumed run; full r3-qualification library 183 passed on final source.
- Native installed inventory: 3 passed, zero ignored. Approval modes4-7 unchanged. Boot modes8/9 predispatch callback_entries=0 / actual-key callback_entries=1; both actual keys=0 and artifacts=0. Positive installed activation passed.
- Genuine exact rollback_restores_last_known_good_with_new_generation --ignored: 1 passed, 0 failed; loops all4 modes (healthy cold LKG, changed successor, original threshold-equality failure, higher-generation restore; revocation/policy zero-key controls; lost-ack receipt-only recovery). Raw final/native/stable/threshold records for all4 modes retained.
- Original joined-first and joined-diagnostic failed runs retained unchanged. Diagnostic successor refusal reason health_clock_epoch_or_age. Subsequent implementation eliminates repeated SQLite opens with persistent autocommit read-only handle; full joined pass is on changed source, not a waiver/rearm/deadline extension. No timeout or expiry increase. No retrospective causal claim for the uninstrumented original failure.
- Feature-off locked build passed; feature-off build integration 21 passed. Strict Python checker tests26 passed; inventory adds exact boot selector, no publication schema changes. fmt/diff pass; structure0 findings; focused clippy lib+operator_saga passed. Broad all-target clippy hits unrelated pre-existing duplicate_mod in router2_installed support (raw log retained, not fixed/waived).
- Independent exact-head agent APPROVE posted in review comment https://github.com/softmax-universe/coglet/pull/543#pullrequestreview-6236070980 . Explicitly COMMENTED using same authenticated account, not a fabricated formal GitHub approval.

Raw evidence recovered from remote checkpoint 8f434125d41ada60e4bdeb4bbabc73c46706447c whose sole parent is this exact head; source diff is empty. Prior-host scratch was unavailable, not silently assumed durable. Fresh resumed checks also retained. Evidence packet attached to card on settlement.

Limits: trusted-local native host scheduling and synthetic CI provisioning; no new adapter/world behavioral qualification. Passing source tests and joined composition do not qualify D2b's separate named policy-clock/audit/probation gates or six-gate freeze. Normal merge queue/actual merge_group green/MERGED/fresh main ancestry still required before card completion.
