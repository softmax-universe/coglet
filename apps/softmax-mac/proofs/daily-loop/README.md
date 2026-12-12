# Steel-Thread silent daily-loop proof

This opt-in engineering executable exercises synthetic speech observations through
RuntimeHost, the installed Face and separately authenticated work router, and the
configured hosted remember/recall/ask executor. It never implements microphone,
playback, screen, overlay, browser, enrollment, Keychain export or installation.
A successful run proves only the silent tool loop, not the parent live daily loop.

## Required invariants

- Use a separately authorized, already provisioned fixture under the current user's
  `Library/Caches/hermes-coglet-fixtures/`. Retain its original identities, immutable
  tuple, WAL, ledger, current authority, real provider and protected Keychain custody.
  Never copy live production history into a new identity or reset it to obtain grants.
- Pin both helper hashes independently to the sibling's installed signed release;
  checking a signature is not notarization or proof of the installed app's operation.
  This executable uses test hooks with those exact helpers, not the installed app UI.
- Startup failure stops; it never invokes reconciliation as a startup workaround.
  Only after three successful results does it SIGKILL its own supervised child and
  explicitly restart. It recalls the same marker without another remember.
- A write result timeout is uncertain. Preserve the evidence and runtime; do not
  retry that assignment or re-run the same attempt. The runner reserves a new
  evidence file exclusively before launch and records an unknown outcome first.
  A new evidence filename does not authorize another run on a consumed fixture:
  the Python runner refuses an existing `runtime.wal` (even empty or symlinked),
  and permanently reserves `.daily-loop-attempt` before starting its Swift owner.
  Never delete either file to retry. This reservation serializes Python proof
  runners only; the native runtime retains its own exclusive WAL writer lock.
  Internal helper restart within the original attempt is still supported.
- SIGINT/SIGTERM and timeout request the Swift owner's irreversible RuntimeHost
  termination fence and synchronous custody reaper (helpers use separate process
  groups). Python bounds cooperative cleanup to five seconds before its SIGKILL
  fallback; forced fallback remains an unknown outcome, not proof of native cleanup.
- No TCC changes, audio output, real input capture, provider result fabrication,
  helper replacement, remote configuration edits or release tags.

## Suggested mechanism

Build on the designated Mac (macOS 14+, Swift 6):

```sh
xcrun swift build --package-path apps/softmax-mac/proofs/daily-loop \
  -Xswiftc -DCOGLET_RUNTIME_TEST_HOOKS
python3 -m unittest discover -s apps/softmax-mac/scripts/tests -v
```

After the sibling has finished installation and the fixture's current authority is
verified, run `python3 apps/softmax-mac/scripts/daily_loop_proof.py --help` and supply
all explicit arguments: `--runtime`, `--app`, `--cogletd-sha256`, `--hub-sha256`,
`--team`, `--evidence` (new private path), and `--acknowledge-live-write`.
There are no defaults for production paths, identities, hashes or signing team.
No provisioning or installation is performed by this command.

The JSON report preserves closed-vocabulary phase receipts only, never native
provider replies or private memory. Exit zero requires every ordered phase,
including crash containment, a different helper PID after explicit restart and
recall of the original marker. Reports always retain unestablished Realtime speech,
screen/exclusion, visible overlay/Escape, installed-app live E2E and notarization
rows. Parent acceptance remains open regardless of this harness result.

## Recovery provenance

Operator-staged originals from `/tmp/t_c40d19f98d954077-run18-wip/` were verified
and committed unchanged in WIP commit `bd24717a` before remote work. Their SHA-256:

- `Proof.swift` (4863 bytes): `f416d50439b828bdef56e43d4d6daf6df34a9e562ec91d3ccd96bd4b1072061c`
- `build_proof.py` (1021 bytes): `6af131a2d7140db2f09a94075cc540f4b86632c05af3fcada9082c072d6a79e1`
- `stage_proof.py` (1306 bytes): `f218d4e95eff9e555ece44cc4137c5621a94e815157c31094c50d2f966d6dad2`

The recovered staging scripts are not retained as runnable tools: they hardcoded a
prior run and another Mac; the recovered host also defaulted to production history
and restarted on startup failure. The maintained harness removes those behaviors.
Original Mini rc19 fixture helper was read-only verified at
`/Users/daveey/Library/Caches/hermes-coglet-fixtures/t_c40d19f98d954077-run16/mount/Softmax.app/Contents/Helpers/cogletd`:
`34be8c219c3476c1aa3fc2b601e1e48117d954aa4a7651f2807b7133b3a2a2b0`.
This is a recovery lead, not the sibling rc20 acceptance artifact.
