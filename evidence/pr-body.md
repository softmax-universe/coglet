## Scope
M3 D2b prerequisite t_6a4dd74bbb254222. Follows merged authenticated approval #536; based on fresh main617273dd. No ADR0019 qualified status, policy-v0, freeze, new wire/grants or second registry.

Required invariant: original Operator and every retained/restore/installed permission share original boot/epoch/high-water/sticky uncertainty and bounded expiry; interrupted observations cannot regain authority after reopen, even with failed diagnostics. Actual key use revalidates under the existing sole-Store writer after receiver waits, without second-writer callbacks or writer-held receiver I/O. Approval and private-state review remain independent.

Mechanism (implementation choice, not a new required procedure): scoped OriginalClockSource commits and holds the existing promotion_clock_check pending guard throughout all live callback owners. Serialized boot-aware OS samples check retained anchor/epoch using an autocommit read-only connection. Explicit retirement only after callback owners terminate atomically audits the final nonregressing sample and clears pending. Drop/crash/fault/failed retirement leave pending. Native probation retains its separate per-operation durable writer sampler. No reset/reanchor or fallback.

Native helper uses the production source, sharing the same original custody with the prepared successor across cold receiver retirement. Explicit synthetic approval-expiry controls remain labeled as such. The boot-change test pins a fault-injection sampler at original acquisition under qualification feature only; it never replaces a live callback.

## Evidence so far (Linux, synthetic CI provisioning)
- Source controls initially 6/pass; full library after concurrency control 183/pass.
- Native installed inventory: 3/pass, zero ignored. Approval modes4–7 unchanged; boot modes8/9 prove predispatch=0 / actual-key callback=1, zero actual signing invocations and no retained artifacts. Positive native installed activation passes.
- structure 0 findings; Python strict checker 26/pass; fmt and diff checks pass.
- Focused clippy lib + operator_saga passes. Broad all-target clippy fails on unrelated pre-existing duplicate_mod in router2_installed support; raw log preserved.
- Locked feature-off build passes. Feature-off tests and final library checks in progress.
- Original joined rollback FAILED at successor probation begin; diagnostic run preserves health_clock_epoch_or_age refusal. No timeout/deadline increase, rearm, or waiver. Reader-handle optimization removes repeated SQLite opens from the source; joined proof is being rerun against that implementation, and all failed runs remain retained. Until genuinely passing, this is NOT qualified.

Remaining before landing: finish genuine joined rollback requalification; exact-head independent APPROVE; all eight required contexts with app15368; normal main merge queue and actual merge_group green; MERGED/fresh main ancestry verification. D2b still owns its policy-clock/audit/probation named gates and six-gate freeze.
