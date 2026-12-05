# Softmax for Mac v0 — real-Mac acceptance

Observed on the **Mac mini**, 2026-11-28 through 2026-11-30 UTC (plus a read-only
launch-at-login readback on 2026-12-01), under acceptance
card `t_01a206030d60a354`. All seven checks below have passing evidence, **scoped
to the candidates named in each row**. This is an incremental acceptance record,
not a general production-readiness certification. The November 30 RC7 rerun
below supersedes the older acoustic, hub and installed-update rows; the original
menu matrix remains historical with new RC7 spot checks. Raw microphone
recordings remain on the mini; none are published.

Installed product at the original acceptance: `com.softmax.app`, `/Applications/Softmax.app`,
**0.0.1-rc7 / build 251**, source
`0367b83e033fc1618462bee03fdb904bafe5fdbf`.
[Signed RC7 release](https://github.com/softmax-universe/coglet/releases/tag/softmax-mac-v0.0.1-rc7),
[release run](https://github.com/softmax-universe/coglet/actions/runs/46252989392).
RC7 remained the newest matching product release when enumerated on November 30.

## RC7 rerun — November 30

RC7 was still the newest `softmax-mac-v*` release at the November 30 readback.
These results address the review of the original report without repeating the
already-passed RC7 actual-login cycle. The [portable ledger](softmax-mac-v0/rc7-final-ledger.json)
retains the scope and caveats of each row.

| Check | RC7 result | Evidence |
|---|---|---|
| Quarantined install / Gatekeeper | PASS via installed Sparkle update from Safari-quarantined RC6/build201. Native Finder copy and Apple's first-open confirmation preceded the update. RC7/build251 strict signature and Gatekeeper accepted Notarized Developer ID. | [Previous install](softmax-mac-v0/rc7-previous-install.json), [installed successor](softmax-mac-v0/rc7-sparkle-installed.json). The initial RC6 signature check raced the Finder copy and is retained as a failed observation, not presented as a pass. |
| Onboarding | PASS retained grants; native RC7 Privacy UI shows Microphone and Input Monitoring granted. No reset or bypass. | [Permissions readback](softmax-mac-v0/rc7-update-recovery.json). |
| Menu | PASS bounded spot check requested by review, **not a new seven-state matrix**. Actual light error/listening/thinking/speaking and dark error/listening/speaking crops; dark Thinking was not captured (the AX label raced the image). Historical full matrix below retained. | [Light observations](softmax-mac-v0/rc7-light-icons.json), [dark observations](softmax-mac-v0/rc7-dark-icons.json), [restoration](softmax-mac-v0/rc7-menu-restoration.json). |
| Acoustic PTT / Face reply / barge-in | PASS with physical LG output to USB mic and AEC retained. HUD peak 0.8146, matching known-hello committed speech, independent microphone reply energy. Matched longer natural control demonstrates truncation, unlike the inconclusive initial short hello. | [HUD timeline](softmax-mac-v0/rc7-natural-result.json), [known-test checks](softmax-mac-v0/rc7-sanitized-checks.json), [natural control](softmax-mac-v0/rc7-long-natural-result.json), [natural waveform](softmax-mac-v0/rc7-long-natural-metrics.log), [barge timeline](softmax-mac-v0/rc7-long-barge-result.json), [barge waveform](softmax-mac-v0/rc7-long-barge-metrics.log). |
| Hub | PASS native dev-router enrollment, isolated endpoint pause → menu offline, resume → connected; finite endpoint exited zero. | [Timeline](softmax-mac-v0/rc7-hub-result.json). During offline observation the popover still said connected while the menu correctly said offline; the proof is specifically of the menu transition. Popover defect: fix card `t_18f3867c8a7f4065`. |
| Sparkle previous → latest | PASS installed RC6/build201 → RC7/build251, **with explicit runtime reconciliation**, not a clean runtime handoff. Actual offer, download, Install and Relaunch replaced the process and executable. | [Offer](softmax-mac-v0/rc7-update-offer.out), [ready](softmax-mac-v0/rc7-update-ready.out), [installed successor](softmax-mac-v0/rc7-sparkle-installed.json), [reconciliation](softmax-mac-v0/rc7-update-recovery.json), [later healthy readback](softmax-mac-v0/rc7-final-native-readback.json). |
| Actual login | PASS existing RC7 post-fix actual login. No new logout/login requested. | [Post-fix login](#post-fix-login). |
| Launch at login registration (`SMAppService`) | PASS read-only on December 1: the installed RC7/build251 process (PID 60914, `/Applications`, started after the RC7 reinstall) shows Settings › General **`Launch at login: enabled`**. That label is the app's `SMAppService.mainApp.status`. | [SMAppService readback](softmax-mac-v0/rc7-smappservice-readback.json) (SHA-256 `290c8e6fc2508b2b9de315b3defda3bdb413b1f45a61eb9b12e3d3a57fad05c3`). See [below](#smappservice-readback). |

The acoustic control's reply energy spans recording-relative 11.75–13.5 seconds;
the interrupted sample has reply energy at 11.75–12.0 seconds and returns to
baseline by 12.25 seconds. Both known-test committed replies contain 29 characters.
Speaking was observed before the Right Option press, then Listening while held.
These coarse physical-microphone bins establish truncation, not intelligibility
or sub-frame cancellation latency. No raw recordings or synthetic input frames
are included.

After Sparkle replacement, the old RC6 candidate's termination left the explicit
`Unclean surface restart` refusal. The authorized **Restart runtime** UI action
reconciled it through the product's documented local surface-ledger reconciliation;
there were no manual file edits or ledger resets. The immediate Settings
snapshot still showed `Runtime: stopped` and the unclean-restart message; independent readback at
09:46:50–09:46:51 UTC showed both Settings `Runtime: running` and menu
`Local runtime: running`. `SUFeedURL` was restored absent while quit; the stable
feed and production verification key were unchanged. This does not claim the
old candidate's shutdown defect was repaired retroactively.

Cause (`t_9765cac4eda5408c`): Sparkle 2.10.1 terminates the host from its
out-of-process progress agent with `NSRunningApplication.terminate` (a
`kAEQuitApplication` Apple Event, resent on a repeated stage-2 request, never a
signal) and relaunches only after the host has exited. That event is handled by
the **terminating** build's `applicationShouldTerminate`. RC6 (tag commit
`78b3a48b`) predates PR #250's surface close (RC7 is `0367b83e`, the #250 merge), so
RC6 exited with the ledger still marked running; RC7 and later close it on this
path. `scripts/test-runtime-termination.py` now sends the same agent quit (twice)
to the real Debug app in CI and requires a clean ledger, a preserved WAL and a
running successor, while SIGKILL stays fail-closed. A clean installed handoff is
first observable on an update **from** RC7 (or later) to a newer signed successor;
that real-Mac confirmation passed on December 5 as recorded below.

### Clean installed RC7 → RC9 handoff — December 5

**PASS**, scoped to the installed Sparkle handoff and unaided local-runtime startup,
under follow-up card `t_3c278d6d804c4434`. This does not repeat or expand the
historical acoustic, menu-state, Hub, or login acceptance. S5b's PR #432 had just
merged but did **not** publish a production release. This test used the existing,
normally published [RC9 release](https://github.com/softmax-universe/coglet/releases/tag/softmax-mac-v0.0.1-rc9)
from December 3, not an ad-hoc archive or a new feed publication.

| Observation | Installed evidence (UTC, December 5) |
|---|---|
| Source | RC7/build **251**, source `0367b83e033fc1618462bee03fdb904bafe5fdbf`; original PID **60914**. Strict/deep codesign and Gatekeeper accepted Notarized Developer ID, team `Z7589R323Y`. |
| Successor | RC9/build **412**, source `608f43990174cf44b29cdf76e602c30b6a985be7`; [successful production release run](https://github.com/softmax-universe/coglet/actions/runs/47211340125). Its published `verification.json` identifies Developer ID, notarization and production-key Sparkle verification. The downloaded DMG and mounted app independently passed Gatekeeper; the app passed strict/deep codesign. |
| Routing and prior health | Acceptance-user `SUFeedURL` was originally absent. At 20:02, exact product RC7 was cleanly quit to configure its immutable RC9 appcast, then relaunched as PID **36929**, with ledger `running=true` and native menu `Local runtime: running`. No runtime restart/reset. |
| Actual Sparkle flow | RC7 offered “Softmax 0.0.1-rc9 is now available—you have 0.0.1-rc7”; **Install Update** led to **Ready to Install**, then real **Install and Relaunch** at 20:04:18. No replacement copy or manual successor launch was used for this handoff. |
| Replacement | Old PID **36929** exited; successor PID **43767**, started at 20:04:18 UTC, executed `/Applications/Softmax.app/Contents/MacOS/Softmax`. Installed Info.plist read back RC9/build412. Installed successor strict/deep codesign and Gatekeeper passed independently. |
| Durable close/reopen | A finite 40-second read-only observer, sampling every 10 ms with zero decode/read errors, saw `running=true` at 20:04:17.093455 (epoch74), **false** at 20:04:18.503804 (epoch75), then **true** at 20:04:23.531569 (epoch76); ledger sequence remained53. Runtime log independently recorded stop20:04:18 and start20:04:23, with no startup failure. |
| Unaided runtime health | PID43767 native menu at **20:05:42** read `Local runtime: running`; Settings › Coglets at **20:05:45** read `Runtime: running` and `Manifest 1.0 · running`. **Restart runtime was never invoked**; no manual or automatic verifier ledger reconciliation/reset was performed. |
| WAL and fixture preservation | WAL inode **69527299** persisted. All three handoff ledger edges observed WAL size **1,305,518,244 bytes**. A later readback verified the entire original **1,300,168,537-byte** baseline as a byte-identical SHA-256 prefix of the growing WAL; configuration, binding and guest hashes were unchanged. No fixture reinstall or WAL deletion/truncation. |
| Cleanup | After the successful health captures, RC9 was cleanly quit (ledger false), only `SUFeedURL` was restored **absent**, and RC9 was normally reopened as PID **51885**. At 20:06:39 its ledger was running; log start20:06:21, no failure. The inspected DMG was unmounted. Production feed and verification key were unchanged. |

The native Install and Relaunch AX call returned `-25204` as the old process
exited; that observer result is not presented as a successful AX receipt.
The actual replacement, version/signature readbacks, clean ledger edge and
unaided successor health establish the handoff. The unrelated same-named app at
`~/Applications/Softmax.app` (PID7138) was left untouched. No audio tests, speaker
volume/mute changes, TCC changes, or crash-refusal weakening were needed.
SIGKILL behavior was not destructively repeated on this installed fixture;
the existing real-process termination regression remains the fail-closed proof.

[Sanitized native and durable observations](softmax-mac-v0/rc7-rc9-clean-handoff.json)
retain timestamps, AX surfaces, ledger-edge hashes, baseline/successor file hashes,
WAL-prefix result, lifecycle log delta and cleanup. Raw private ledger snapshots
and the baseline WAL remain only on the mini under
`~/.hermes/cache/scratch/t_3c278d6d804c4434/`; no private WAL records or microphone
recordings are published. The inspected RC9 DMG SHA-256 was
`e928c10dfeb95a79c22724108e2726bb9c89a17de6cfb6dfc1889218a1b636a7`.


| RC7 spot check | Light | Dark |
|---|---|---|
| Needs attention | ![RC7 error light](softmax-mac-v0/rc7-light-Needs-attention-icon.png) | ![RC7 error dark](softmax-mac-v0/rc7-dark-Needs-attention-icon.png) |
| Listening | ![RC7 listening light](softmax-mac-v0/rc7-light-Listening-icon.png) | ![RC7 listening dark](softmax-mac-v0/rc7-dark-Listening-icon.png) |
| Thinking | ![RC7 thinking light](softmax-mac-v0/rc7-light-Thinking-icon.png) | Not captured |
| Speaking | ![RC7 speaking light](softmax-mac-v0/rc7-light-Speaking-icon.png) | ![RC7 speaking dark; original filename mislabeled Thinking](softmax-mac-v0/rc7-dark-Thinking-icon.png) |

**Evidence correction:** the dark file named `Thinking` visibly contains the
Speaking eyes-and-mouth icon, not the Thinking dots. The AX observation raced
capture. Original filenames, manifests and historical ledgers remain unchanged
for provenance; their dark-Thinking claim is superseded here. The Needs-attention
crops are byte-identical to the older static error icons. The acoustic press
falls approximately at the energy-end bin; recorder-start and wall-clock
sampling are not synchronized tightly enough for latency measurement.

Additional source evidence: [Safari download provenance](softmax-mac-v0/rc7-previous-download.json),
[pre-recovery error](softmax-mac-v0/rc7-runtime-error.out),
[update offer screenshot](softmax-mac-v0/rc7-sparkle-offer.png),
[ready screenshot](softmax-mac-v0/rc7-sparkle-ready.png).
Evidence paths identify the local test recorder only; audio contents are not included.

Recovered archives were independently manifest-checked before this update:
RC7 progress SHA-256 `bc49dfe95ceac75bd2a9f92e65d40f964b689fa04e8530856852f24131663d8d`;
RC7 update SHA-256 `8c000337f5353e5ca5e97e7c7112d6a8db7b79500ca87d7328a70f1bfa0fcf8f`.
The separate later healthy-readback JSON resolves the stale Settings snapshot.

## Historical results (superseded where noted above)

| Check | Result and candidate | Evidence |
|---|---|---|
| Quarantined signed install / Gatekeeper | **PASS, RC4 historical**. Safari quarantine retained; native Finder copy and first-open confirmation; actual executable in `/Applications`, not AppTranslocation. Apple reported no malicious software, with no unidentified-developer dialog. | Card attachment `rc4-progress.md` and `rc4-acceptance-evidence.log.gz`. RC4 DMG SHA-256 `80bfd39adaaa29488f631f0be63af1208c268fc0befcad3a8a2f5246b3e6674c`. Strict signing and `spctl` independently pass on installed RC7 too. RC7's direct-copy install is **not** new browser-quarantine proof. |
| Microphone / Input Monitoring onboarding | **PASS, RC4; retained through successors**. Live Privacy UI showed both granted, including RC6; RC7 repair handback confirmed retained grants. | Card installation/onboarding evidence and RC7 repair receipt. No TCC reset or authentication bypass. |
| Every menu state, light and dark | **PASS, RC5 update state / RC6 remaining states**. Fourteen product-only crops cover seven states on both actual backgrounds. | [Crops below](#menu-state-crops). Actual pixels were checked, rather than trusting requested appearance labels. Reduce transparency was temporarily needed for the last six crops; original appearance/transparency/menu-background settings were restored. |
| Acoustic hello → moving HUD → Face reply → barge-in | **PASS, RC6, bounded acoustic instrumentation**. Independent physical LG output → USB mic with AEC retained; actual HUD level changed `0.01297 → 0.86374 → 0.00275`. Checksum-valid original WAL yielded known-test `speech.speak_chunk` / `contains_hello=true`. Physical microphone measurement found reply energy after stimulus ended, and a Right Option press during Speaking changed the native Face to Listening and cut the output. | [HUD samples](softmax-mac-v0/rc6-actual-meter.log), [known-test checks](softmax-mac-v0/rc6-sanitized-checks.json), [reply waveform statistics](softmax-mac-v0/rc6-acoustic-metrics.log), [barge timeline](softmax-mac-v0/rc6-barge2-result.json), [barge waveform statistics](softmax-mac-v0/rc6-barge2-metrics.log). No synthetic mic frames, file transcription or loopback-only evidence. Not a subjective intelligibility or sub-frame latency claim. |
| Dev hub enrollment / offline / recovery | **PASS, RC6**. Real signed app enrolled against a task-only encrypted dev router. Pausing that endpoint produced Router offline; resuming produced Router connected. | [Native timeline](softmax-mac-v0/rc6-hub-result.json). Only the endpoint was paused, not the shared network. Finite server exited successfully; remaining task pairing is intentionally offline. |
| Installed Sparkle previous → latest | **PASS at execution, RC2 → RC4, RC4 → RC5, RC5 → RC6**. Actual offer/download/Ready to Install/Install and Relaunch; new `/Applications` executable and successor version/signature verified. | [RC5 → RC6 menu/update timeline](softmax-mac-v0/update-menu-result.json), plus card RC4/RC5 receipts. RC6 was newest at that test. Only the acceptance user's `SUFeedURL` was temporarily routed to an immutable RC appcast and restored **absent** while quit. Production key verification retained; stable feed unchanged. RC7 archive verification is **not** an installed Sparkle RC7 pass. |
| Launch at login / healthy actual relogin | **PASS, repaired RC7**. Registration enabled (current status read back on December 1, [SMAppService readback](softmax-mac-v0/rc7-smappservice-readback.json)); post-fix user-assisted logout/login produced a new loginwindow, automatically running exact product/helper and successful runtime initialization, without a manual product open/reset/restart by the verifier. | [Post-fix login evidence](softmax-mac-v0/postfix-login-evidence.log) and [details below](#post-fix-login). This closes the previously failing RC6 startup row, not a fresh speech/hub-connectivity test. |

## Menu-state crops

| State | Light | Dark |
|---|---|---|
| Ready (RC6) | ![Ready, light](softmax-mac-v0/rc6-ready-light-icon.png) | ![Ready, dark](softmax-mac-v0/rc6-ready-dark-icon.png) |
| Listening (RC6) | ![Listening, light](softmax-mac-v0/rc6-light-Listening-icon.png) | ![Listening, dark](softmax-mac-v0/rc6-dark-Listening-icon.png) |
| Thinking (RC6) | ![Thinking, light](softmax-mac-v0/rc6-light-Thinking-icon.png) | ![Thinking, dark](softmax-mac-v0/rc6-dark-Thinking-icon.png) |
| Speaking (RC6) | ![Speaking, light](softmax-mac-v0/rc6-light-Speaking-icon.png) | ![Speaking, dark](softmax-mac-v0/rc6-dark-Speaking-icon.png) |
| Hub disconnected (RC6) | ![Offline, light](softmax-mac-v0/rc6-light-Hub-disconnected-icon.png) | ![Offline, dark](softmax-mac-v0/rc6-dark-Hub-disconnected-icon.png) |
| Needs attention (RC6) | ![Error, light](softmax-mac-v0/rc6-light-error-icon.png) | ![Error, dark](softmax-mac-v0/rc6-dark-error-icon.png) |
| Update available (RC5) | ![Update, light](softmax-mac-v0/rc5-update-light-icon.png) | ![Update, dark](softmax-mac-v0/rc5-update-dark-icon.png) |

## SMAppService readback

Read-only on **December 1, 2026 07:08 UTC**, on the Mac mini, against the
installed `/Applications/Softmax.app` **0.0.1-rc7 / build 251**
(`com.softmax.app`, PID `60914`). The process started 2026-11-30 01:38:27 PST
(09:38:27 UTC), after the RC7→RC6→RC7 reinstall/Sparkle sequence, so this
status postdates the [post-fix login](#post-fix-login) evidence. Its launchd
application job is `application.com.softmax.app.…`.

The existing Settings window was switched to its **General** tab, which only
changes navigation. The AX tree then read `Launch at login: enabled`. The
app sets that label (`LoginItemControls` in `Windows.swift`) from
`LoginItemStatus(serviceRawValue: SMAppService.mainApp.status.rawValue)`,
refreshed at process start and on app activation (`ShellModel.refreshPermissions`). No register,
unregister or Login Item Settings button was pressed. `sfltool dumpbtm`
needs administrator authorization, which was not requested, so this readback
uses the app's own status. `SUFeedURL` remained absent.

## Post-fix login

David confirmed completion of the post-fix logout/login request. Read-only
verification on November 30 at **01:13–01:17 UTC** found:

- New user loginwindow PID `6276`, started **November 29 18:25:23 UTC**
  (`10:25:23 PST`), after RC7 installation.
- Exact installed product PID `7169` and `softmax-hub-link` PID `7209`, started
  **18:25:37 UTC**. Matching launchd application job: running, runs `1`, never exited.
- Preserved runtime lifecycle log: clean `runtime stopped` at **18:16:22 UTC**,
  then `runtime started` at **18:25:41 UTC**, with no subsequent stop/startup error.
  In the release-pinned `RuntimeHost.swift`, that success message follows actual
  session/backend/pump initialization and precedes returning `.running`.
- Strict deep codesign verification succeeded; `spctl -a -vvv` accepted
  **Notarized Developer ID**; original `SUFeedURL` remained absent.
- Exact-PID native menu showed Hub disconnected / Router offline or connecting,
  consistent with the intentionally stopped task dev endpoint, not Needs attention.

The verifier did **not** manually open, terminate, restart or reconcile the app
before reading this evidence. The Settings popover was not visually verified in
this run: the independent CI user's desktop was on-console while the acceptance
user's session was in the background. No session switch or CI interruption was
performed; the finite inspection agent exited and was unloaded. The evidence
establishes automatic launch and successful runtime initialization, not a fresh
current acoustic round trip or exclusion of every possible later silent stall.

## Failures found and repairs

- RC3 native Speech callback isolation crash: repair producer
  `t_01a2207afd43bca6`; later candidates no longer crashed on speech consent.
- RC4 multichannel capture/downmix silence: `t_01a2219cceb0d708`, delivered RC5.
- Hardened RC5 interpreter data mappings requested `MAP_JIT`, failing before guest
  execution: [PR #236](https://github.com/softmax-universe/coglet/pull/236),
  repair `t_01a222cf60e8f9ee`, delivered RC6. Actual RC6 acoustic acceptance followed.
- RC6 automatic login launched into an unclean-surface refusal: repair
  `t_01a225c9d514b8cb`, [PR #250](https://github.com/softmax-universe/coglet/pull/250),
  delivered signed RC7. Real ordinary AppKit quit/plain relaunch passed before
  the actual post-fix login above. Crash/SIGKILL remains fail-closed; no automatic
  ledger reset was introduced. The first historical dirty event's cause is unknown.
- RC7 hub popover said `Router connected` while the menu said offline
  (RC6 was correct): fix card `t_18f3867c8a7f4065`.
- After the RC6→RC7 Sparkle Install and Relaunch, the RC7 runtime started in the
  `Unclean surface restart` refusal and needed the **Restart runtime** UI action:
  fix card `t_9765cac4eda5408c`.
- After each RC7 voice reply the Face returned to Idle but the menu showed
  **Needs attention** (in the barge-in run, while the Face still showed Thinking): fix card `t_29d2170e74aa4939`. See Known anomalies.
- [PR #251](https://github.com/softmax-universe/coglet/pull/251) repaired the native
  termination test's cleanup-observer join, not a new installed RC7 regression;
  independent review and required/native queue checks passed. No new release was
  inferred necessary for that test-only correction.

**Known anomalies:**

- **Needs attention after replies (RC7).** In the natural run the Face went
  Listening → Thinking → Speaking → `Face, Idle`, and the menu item then
  changed to `Softmax, Needs attention, Router offline` and stayed there
  through the final observation. In the barge-in run (Speaking → Listening →
  Thinking → Idle) Needs attention appeared while the Face still showed
  Thinking, and it also persisted
  ([natural](softmax-mac-v0/rc7-long-natural-result.json),
  [barge-in](softmax-mac-v0/rc7-long-barge-result.json)). The dev router was
  intentionally offline. The cause has not been determined, and the reply and
  barge-in results above do not depend on it. Owner: `t_29d2170e74aa4939`.
- **Runtime pane copy.** The Runtime settings pane has a fixed sentence
  (`RuntimeSettings.swift`): "Speech output is currently an unavailable Face
  sink, not a playback-success claim." It is shown regardless of state, so it
  does not show that playback failed. Playback is shown instead by the
  independent physical microphone. The control run recorded reply energy at
  11.75–13.5 s, after the stimulus ended, and the barge-in run shows the
  truncated reply. The copy appears to be out of date. Confirming that and fixing it is part of
  `t_29d2170e74aa4939`.
- **Dark Thinking evidence.** `rc7-final-ledger.json` says dark Thinking was
  captured in RC7. That claim is superseded: `rc7-dark-Thinking-icon.png`
  shows Speaking. Dark Thinking is covered by the RC6
  [crop](softmax-mac-v0/rc6-dark-Thinking-icon.png).

**Known limitation:** nine historical local `FaceRuntimeWorkerTests` failures
were disclosed by the diagnostic producers and are **not claimed fixed here**.
This physical record does not override those failures or unrelated release gates.
Original runtime fixture/configuration/WAL/ledger and grants were preserved.
The unrelated similarly named Mindister app was not controlled. No audio,
invitation, raw WAL or private runtime configuration was exported.

## Evidence custody

Original card attachments and hub evidence retain full provenance. The recovered
RC6 progress archive SHA-256 is
`7f4fcf9ca31ed0605d75b92cfe03f4f3c5e5b43cb030b4f8899e75274c8d596a`;
completed-menu archive SHA-256 is
`36bd7d4ccf093eb10e4baaee3740047bedd7e49e52455256679ba2832e1cadb7`.
Both were independently rehashed on November 30 before extracting the bounded
product-only evidence alongside this report. The login log is a redacted copy
of this run's native readback (certificate subject and unstable AX pointers omitted).
Report landing and the acceptance card's independent final review remain separate
completion gates; this document alone does not assert those gates have completed.
