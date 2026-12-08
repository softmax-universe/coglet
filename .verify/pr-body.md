## Required invariant

Follow L4b-2a PR #554 (merged f5d98bb79bb0) with one opt-in installed startup/lifetime owner. Preserve the original authenticated native provider + speech/control session and installed Store/router. Fence before teardown; process loss must retain original unknown/known terminal custody without reconnect, effect replay, consent renewal or successor disclosure. RuntimeHost default refusal stays closed. Full L4 qualification stays with t_e13cb1a2f0d84add.

## Suggested mechanism implemented

- Explicit BrowserInstalledSupervisor::open composes the existing signed installed-owner constructor and Rust/Swift original-control peer; native handoff only after durable starting/running transitions.
- Reuse the hub StateLock with a same-process browser lease; lifetime metadata and original WorkRouter recovery share the same Store file. No new database, executor or wire protocol.
- Finite poll and trusted original-driver seam; Stop/revoke/capture/disconnect/driver-loss retirement fences native provider/speech and browser/router before durable cancellation. Failed durability leaves publication closed and can only retry custody.
- Recovery cancels retained local-pair items, preserves known terminal bytes, and writes nonretryable unavailable / details.effect=unknown for unresolved originals. Foreign pairs remain untouched; no recovered speech/clock lease or provider terminal is generated.

## Explicit boundaries

This is an opt-in embedding owner, not default coglet-hub serve/RuntimeHost activation, native browser enrollment or an automatic provider final-writer loop. drive_original remains a finite trusted host callback; it cannot safely drop/recreate a Pending original publication. Existing typed actuator/final-writer ownership and separate L4 acceptance remain required. No ABI, provider-key, browser signing, opt-in or consent bypass changes.

The new signed integration selector uses the existing explicit fixture-only runtime feature and embedded native adapter grants, not filesystem listener admission (assigned scratch paths exceed Darwin UDS pathname bounds). Production adapter validation is unchanged.

## Verification status

Exact reviewed head6256be51a121493b9512b61461e88efce1c337c6: 1,071 additions + 14 deletions = 1,085 LOC.

- Store/process inventory: 7 passed / 0 failed / 0 ignored, including actual SIGKILL child cuts at committed starting/running states, original-terminal preservation, foreign-scope isolation, audit-failure rollback, first-boot legacy custody, generation overflow and same-process ownership. One child helper is a no-op in the parent inventory; do not count it as a third crash scenario.
- Signed installed supervisor startup/original-control/fence selector: 1 passed / 0 failed. Real signed DeviceHandler + compiled guests + TLS, embedded browser fixture. Stale SDK borrower refused after host retirement and no terminal/flush emitted.
- Existing original-control signed Rust/Swift regression: all 10 passed / 0 failed / 0 ignored on this exact head, including successful once-only completion, abandoned/partial disclosure refusal and admission/barrier controls.
- Runtime strict default AND browser-provider-native lib/tests clippy (--no-deps): both PASS. Hub strict Darwin lint FAILED on unchanged build/r3.rs26 needless_return; retained honestly, not waived or suppressed. Protected CI still required.
- Structure: 0 findings / 50 packages / 127 edges; quarantine: 0; fmt and diff checks PASS.
- Blind-first independent exact-head source review by sa-0-2b83da84: APPROVE, all 3 axes PASS. Required inline judge telemetry recorded via repopt record-judge --lane coglet --verdict approve --pr560 (event450). Review does not qualify default startup or full L4.

Initial signed fixture failures retained: missing embedded runtime clock mapping, then the fixture pre-reserving the selected browser stream claim. Fixed solely in the explicit embedded fixture: initialize its real supervised clock and leave the selected original stream's actual one-shot claim available. Production adapter validation unchanged. These prerequisite failures are not erased by the later pass.

All required CI/review/merge-queue gates remain required. No check waivers, including the unrelated docs-policy failure if it recurs.
