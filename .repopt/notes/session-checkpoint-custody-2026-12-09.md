# Session recovery: a checkpoint is not a clean product head

Scout card `t_4a67058601e64bbb`; source snapshot `8d16089929c652be7d15853290b5982612f72205`. Read-only product audit, discovery OFF. Supplied 57 failed / 9 timed-out in 24h is pass context, not a recounted cohort or incident rate.

## Required invariant

A recovery checkpoint preserves bytes, not review, cleanliness, completed-effect proof or replay authority. Reconcile the current owner, original effect and exact Git ancestry/path delta before selecting recovery source. Preserve unknown outcomes and concrete product findings separately from transport/storage symptoms. Do not replay unknown mutations, replace a leased owner, raise caps, override human/Vetter holds or attach product work to infrastructure dependencies.

## Suggested mechanism

Read only each selected card's latest run, last five comments and current holds/waits; inspect the exact referenced branch/commit/PR. If a clean source commit already exists beneath an artifact-only checkpoint, retain both as evidence and let the existing owner resume the clean source subject to its current instructions and all normal review/CI/queue gates. Do not reset, delete or force-push the owner's recovery branch. Commands below are read-only checks, not a mandatory recovery recipe.

## New concrete recovery trap

`t_0a8157e13076440d`, operator comment55739 at 23:29:29Z, distinguishes clean Slice3 `be9bad77faa095bc7cba0a5ea95d7b9e6b23b661` from automated session-save failure checkpoint `8e5f602a8d4841f375316a7d4c2ef4037f146a36`.

Independent remote object/API readback verified:

- Clean commit's parent is merged PR609 `47b6949862dcf61ec6848162656c05848bedd814`; its delta is five owned Hub source/test files, +1120/-31.
- Checkpoint parent is exactly that clean commit. `git diff-tree --no-commit-id --name-only -r 8e5f602a8d4841f375316a7d4c2ef4037f146a36` returns 396 paths, all within `coglets/fast-loop-work/target/`, zero others. GitHub's default commit response returned only 300 paths; that partial response was not treated as the full count.
- `gh pr view 609 -R softmax-universe/coglet --json state,mergeCommit,mergedAt` independently returned MERGED at 22:24:59Z with the above merge commit. Slice2 landing is not Slice3 landing or installed executor qualification.

Latest run at audit readback is active `37c3dfb1-03bb-401a-b100-f62f335fbbb2` on worker-a2, begun 23:29:04Z; `last_error=storage_unavailable` is residual card state, NOT a failed verdict on this active run. Comments55683/55702/55703 retain operator handling of the separate vetter-hub spawn/capability issue. Nothing in this sample proves an agent shipped the dirty checkpoint, repeated a mutation or disobeyed comment55739. Record the observed recovery trap, not an invented replay incident.

## Separate recurring failure observations

1. Installer `t_6d8bbcc96bc842ea`, comment55691: failed worker-a4 run `261579a8-2cd2-4b7e-a5ae-faaed32fb642` at 22:51:26Z reports that the conversation write could not be confirmed. The banner explicitly says some actions may already have run. Underlying exception/HTTP body is absent from the bounded tail: no disk-full, lock, CAS or universal outage attribution.
2. The same installer card separately retains `last_error=Worker worker-a4 missed heartbeat lease (2026-12-09T23:23:42.172178+00:00)`. This is a later lease-loss observation, not another name for the save failure. Latest run is active worker-a1 `96f2f116-4479-467b-a96c-4b7e5b727a93`, begun 23:23:58Z, with no run error. Do not label the replacement failed or infer why the prior heartbeat stopped.
3. Installed-Work checkpoint selection above remains its own source-bound quiz observation, separate from both installer failures. No failed run ID is inferred from its residual card error or from the checkpoint timestamp.

No new gateway-disconnect-with-unknown-turn-outcome signature was observed in these selected latest tails. Existing [six-record audit](session-gotchas-2026-12-08.md) and quiz entries retain that distinct class; its absence here does not prove fleet recovery. No historical run/session backfill or retry was used to manufacture coverage.

## Product findings, completed effects and untouched holds

- Installer comment55680 and independently fetched PR607 review comment7568213448 preserve two P0s at reviewed head `1cde7165ad254678a695208ada0b7c62d3b634ac`: Linux `operator.rs` lacks compiled qualification; compiled transform gate's LogOnly host rejects guest WASI filesystem calls. The review also requires a positive compiled WASI signing/retention test. Fresh PR607 readback is OPEN at that head. These are product review findings, not consequences proved by the later save/lease symptoms; this audit did not execute their tests or waive them.
- Provisioning `t_52ba349366184bd4` latest run `76d5d103-7cb0-4eac-8ddc-7b4f6e6fa362` is deliberately BLOCKED on active physical-step hold4500301e-8014-45f8-a346-85a092c238bf, not newly failed because residual `last_error` says storage unavailable. Owner comments55652/55653 and the current hold retain RC18/build564 activation and require immediate local authentication/status capture. No account-connected/S1–S5 pass is inferred. Authentication, enrollment, installation, provider setup and the hold remain untouched; no billing or credential request.
- Completed comparison cards Work `t_3da46f6ef7934db8`, FSF3 `t_b8403a80c2f641ef` and FSF5 `t_ca1a6ffc47614d48` have completed latest runs rather than current failure verdicts. Work's comments54750/54844 explicitly retain the bounded synchronous scope and the separate async/provider/timer/installed gaps. Completion is not authorization to replay earlier work or expand its acceptance. Their product qualification was not rerun here.

## Deduplication and ownership

Read lens/scout role, current notes/29-row quiz, prior bounded-audit completion handoffs, and searched all `docs/ideas/` and `docs/specs/` without excluding passed/rejected/weak-evidence. The passed cornet runtime-coordination proposal and checkout-health spec do not cover artifact-only Git recovery checkpoints. Independent read-only dedup review agrees this narrow operational rule is new; no feature proposal or campaign is warranted.

Infrastructure inventory uses exact lane filtering and pagination, not title-only ownership assumptions. Existing Hermes owner `t_66bf8b099fe04576` is running for vetter-hub spawn/teardown; current `t_7d53404e1e64468b` is dependency-blocked for its receipt-activation boundary, not proof of the cause of these individual failures. Historical lease/gateway owner `t_6d164df25aa64468` is done and preserves unknown causes and separately proven acceptance windows. No duplicate repair, cross-lane edge, restart, drain/fencing prerequisite, cap change, protected-session ping or inference-route change was proposed.

This is six selected product cards, with three source-bound observations retained separately, not an exhaustive failure census. Append the three quiz rows without collapsing recurring signatures. Publish only this notes/quiz memory delta after doctor --quiz, independent exact-head review and normal required CI/merge queue. Validation and landing receipts belong on the card/PR, never trailing evidence commits.
