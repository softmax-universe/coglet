# Softmax for Mac v0 — real-Mac acceptance

Observed on the **Mac mini**, 2026-11-28 through 2026-11-30 UTC, under acceptance
card `t_01a206030d60a354`. The RC7 follow-up below addresses the independent
review's missing current-candidate install/update, acoustic, hub and menu checks.
It retains the already-passed RC7 login proof without another logout/login.
The complete seven-state menu matrix remains historical; RC7 has the requested
light/dark spot-check, not a new full matrix. The RC6 → RC7 update required
explicit runtime reconciliation, disclosed below. This is not a general
production-readiness certification. Raw microphone recordings remain on the
mini; none are published.

Current installed product: `com.softmax.app`, `/Applications/Softmax.app`,
**0.0.1-rc7 / build 251**, source
`0367b83e033fc1618462bee03fdb904bafe5fdbf`.
[Signed RC7 release](https://github.com/softmax-universe/coglet/releases/tag/softmax-mac-v0.0.1-rc7),
[release run](https://github.com/softmax-universe/coglet/actions/runs/46252989392).
RC7 remained the newest matching product release when enumerated on November 30.

## RC7 follow-up results — November 30

The same signed RC7/build251 was tested in the unlocked acceptance user's console
on the mini. No synthetic microphone frames, file transcription, raw audio upload,
TCC bypass or control of the unrelated Mindister app was used.

| Check | Current evidence and bounds |
|---|---|
| Signed install / Gatekeeper | **PASS, RC7 via installed Sparkle successor.** Safari-downloaded quarantined RC6 was installed with native Finder Copy/Paste, followed by Apple's first-open confirmation. Actual Sparkle RC6 → RC7 replacement produced build251 and a new PID, with strict deep signature success and `spctl` acceptance as Notarized Developer ID. The [final native readback](softmax-mac-v0/rc7-final-native-readback.json) records the exact `/Applications/Softmax.app/Contents/MacOS/Softmax` executable. This is the reviewer's combined install/update route, not a separate browser download of RC7. [Install](softmax-mac-v0/rc7-previous-install.json), [successor verification](softmax-mac-v0/rc7-sparkle-installed.json). |
| Microphone / Input Monitoring | **PASS, retained RC7 grants.** The post-update native Privacy panel explicitly reported both granted. No new consent/reset was needed. [Readback](softmax-mac-v0/rc7-update-recovery.json). |
| Menu in light/dark | **PASS, RC7 spot-check requested by review.** Actual light-gray and black backgrounds verified. Light: Needs attention, Listening, Thinking, Speaking. Dark: Needs attention, Listening, Thinking. Dark Speaking was not sampled; Ready/offline/update full-matrix coverage below remains historical. [Light samples](softmax-mac-v0/rc7-light-icons.json), [dark samples](softmax-mac-v0/rc7-dark-icons.json), [restoration](softmax-mac-v0/rc7-menu-restoration.json). |
| Acoustic PTT → Face reply → barge-in | **PASS, RC7 bounded acoustic measurement.** Independent physical LG output → USB microphone, AEC retained; native HUD peak `0.814605712890625`, Listening/Thinking/Speaking. Original checksum-valid WAL known-test checks recorded speech containing hello. Matched longer-phrase controls committed 29-character speech actions: natural reply energy occupied recorder bins 11.75–13.5 s; interrupted reply 11.75–12.0 s, returning to baseline by 12.25 s. An injected native Right Option event during Speaking changed the native Face to Listening. This is physical output/truncation evidence, not subjective intelligibility or sub-frame latency. [Hello timeline](softmax-mac-v0/rc7-natural-result.json), [known-test checks](softmax-mac-v0/rc7-sanitized-checks.json), [natural control](softmax-mac-v0/rc7-long-natural-result.json), [natural waveform](softmax-mac-v0/rc7-long-natural-metrics.log), [barge timeline](softmax-mac-v0/rc7-long-barge-result.json), [barge waveform](softmax-mac-v0/rc7-long-barge-metrics.log). |
| Dev hub enrollment / offline / recovery | **PASS, RC7.** Native enrollment against task dev router; endpoint-only pause → menu Router offline → resume → Router connected. The settings label briefly remained connected while the menu correctly reported offline; no claim of atomic UI updates. Finite endpoint exited 0, shared network untouched. [Timeline](softmax-mac-v0/rc7-hub-result.json). |
| Installed Sparkle previous → latest | **PASS for replacement, with explicit runtime reconciliation.** Actual RC6/build201 offer/download/Install and Relaunch to latest RC7/build251; production signature validation retained. Original absent `SUFeedURL` restored while quit. The old candidate's termination left an unclean-surface refusal, and authorized UI Restart runtime restored running; not a seamless runtime-handoff claim. [Details](#rc6--rc7-installed-update-and-reconciliation). |
| Launch at login / actual relogin | **PASS, existing RC7 proof retained.** See [post-fix login](#post-fix-login). No new logout/login or reboot was performed. |

### RC7 menu spot-check crops

Reduce Transparency was temporarily **on** for these samples, producing actual
light-gray/black menu backgrounds. Original Dark appearance and Reduce
Transparency **off** were restored, as the restoration record shows.

| State | Light | Dark |
|---|---|---|
| Needs attention | ![RC7 error, light](softmax-mac-v0/rc7-light-Needs-attention-icon.png) | ![RC7 error, dark](softmax-mac-v0/rc7-dark-Needs-attention-icon.png) |
| Listening | ![RC7 listening, light](softmax-mac-v0/rc7-light-Listening-icon.png) | ![RC7 listening, dark](softmax-mac-v0/rc7-dark-Listening-icon.png) |
| Thinking | ![RC7 thinking, light](softmax-mac-v0/rc7-light-Thinking-icon.png) | ![RC7 thinking, dark](softmax-mac-v0/rc7-dark-Thinking-icon.png) |
| Speaking | ![RC7 speaking, light](softmax-mac-v0/rc7-light-Speaking-icon.png) | Not sampled |

### RC6 → RC7 installed update and reconciliation

At 09:32–09:40 UTC, native Finder **Copy “Softmax” → Paste Item → Replace**
installed the Safari-quarantined RC6/build201 DMG. The first-open dialog said
Apple checked the download and found no malicious software. A signature probe
ran before Finder finished copying and returned invalid-format. A separate
post-copy strict verification succeeded before launch in the worker's tool
transcript, but that output was not archived. The archived current-candidate
signature pass is the post-update RC7 verification. The transient diagnostic
is preserved in the install record, not represented as a signature pass.

RC6 PID `55750` was confirmed at the exact `/Applications` executable in
[this readback](softmax-mac-v0/rc6-opened.json), then quit normally. Only
`SUFeedURL` was temporarily set to the immutable RC7 appcast.
Reopened RC6 PID `57047` showed the real RC7 offer, downloaded it and reached
Ready to Install. **Install and Relaunch** produced RC7/build251 PID `58248`;
strict codesign and Gatekeeper succeeded. The AX action observer lost its expected
stdout as the old process terminated; independent version/path/PID readback,
not that observer assertion, establishes replacement.

![Actual RC6 to RC7 Sparkle offer](softmax-mac-v0/rc7-sparkle-offer.png)

![Actual Sparkle Ready to Install](softmax-mac-v0/rc7-sparkle-ready.png)

The successor initially displayed **Unclean surface restart: use Restart runtime
for explicit local reconciliation**. RC6 predates the ordinary-termination repair
in RC7; this observation is consistent with that already-owned failure, not proof
that every update shuts down cleanly. Preserve [the pre-recovery error](softmax-mac-v0/rc7-runtime-error.out).
The app was quit normally to restore `SUFeedURL` to absent, then reopened as PID
`60914`. After the explicitly authorized **Restart runtime** UI action, the
initial settings sample still said stopped with the unclean message, while the
menu readback said **Local runtime: running**; that record has no per-field
timestamps. Both grants remained present. A separate timestamped follow-up at
09:46:50–09:46:51 UTC confirmed **Runtime: running** in Settings and
**Local runtime: running** in the menu. The menu remained Hub disconnected /
Router offline because the finite dev router had already stopped. No
configuration, WAL or ledger file was manually reset. Stable feed/key were not
modified by the operator. [Initial recovery evidence](softmax-mac-v0/rc7-update-recovery.json),
[final executable and UI readback](softmax-mac-v0/rc7-final-native-readback.json).

The first short-hello interruption trial was inconclusive and is not used as
barge-in proof; the matched longer natural/interrupted controls supersede it.
Post-utterance Needs attention states remain visible in the timelines; these
records prove the bounded interactions, not absence of all later UI warnings.

## Historical results (candidate-scoped; superseded where rerun above)

| Check | Result and candidate | Evidence |
|---|---|---|
| Quarantined signed install / Gatekeeper | **PASS, RC4 historical**. Safari quarantine retained; native Finder copy and first-open confirmation; actual executable in `/Applications`, not AppTranslocation. Apple reported no malicious software, with no unidentified-developer dialog. | Card attachment `rc4-progress.md` and `rc4-acceptance-evidence.log.gz`. RC4 DMG SHA-256 `80bfd39adaaa29488f631f0be63af1208c268fc0befcad3a8a2f5246b3e6674c`. Strict signing and `spctl` independently pass on installed RC7 too. RC7's direct-copy install is **not** new browser-quarantine proof. |
| Microphone / Input Monitoring onboarding | **PASS, RC4; retained through successors**. Live Privacy UI showed both granted, including RC6; RC7 repair handback confirmed retained grants. | Card installation/onboarding evidence and RC7 repair receipt. No TCC reset or authentication bypass. |
| Every menu state, light and dark | **PASS, RC5 update state / RC6 remaining states**. Fourteen product-only crops cover seven states on both actual backgrounds. | [Crops below](#menu-state-crops). Actual pixels were checked, rather than trusting requested appearance labels. Reduce transparency was temporarily needed for the last six crops; original appearance/transparency/menu-background settings were restored. |
| Acoustic hello → moving HUD → Face reply → barge-in | **PASS, RC6, bounded acoustic instrumentation**. Independent physical LG output → USB mic with AEC retained; actual HUD level changed `0.01297 → 0.86374 → 0.00275`. Checksum-valid original WAL yielded known-test `speech.speak_chunk` / `contains_hello=true`. Physical microphone measurement found reply energy after stimulus ended, and a Right Option press during Speaking changed the native Face to Listening and cut the output. | [HUD samples](softmax-mac-v0/rc6-actual-meter.log), [known-test checks](softmax-mac-v0/rc6-sanitized-checks.json), [reply waveform statistics](softmax-mac-v0/rc6-acoustic-metrics.log), [barge timeline](softmax-mac-v0/rc6-barge2-result.json), [barge waveform statistics](softmax-mac-v0/rc6-barge2-metrics.log). No synthetic mic frames, file transcription or loopback-only evidence. Not a subjective intelligibility or sub-frame latency claim. |
| Dev hub enrollment / offline / recovery | **PASS, RC6**. Real signed app enrolled against a task-only encrypted dev router. Pausing that endpoint produced Router offline; resuming produced Router connected. | [Native timeline](softmax-mac-v0/rc6-hub-result.json). Only the endpoint was paused, not the shared network. Finite server exited successfully; remaining task pairing is intentionally offline. |
| Installed Sparkle previous → latest | **PASS at execution, RC2 → RC4, RC4 → RC5, RC5 → RC6**. Actual offer/download/Ready to Install/Install and Relaunch; new `/Applications` executable and successor version/signature verified. | [RC5 → RC6 menu/update timeline](softmax-mac-v0/update-menu-result.json), plus card RC4/RC5 receipts. RC6 was newest at that test. Only the acceptance user's `SUFeedURL` was temporarily routed to an immutable RC appcast and restored **absent** while quit. Production key verification retained; stable feed unchanged. RC7 archive verification is **not** an installed Sparkle RC7 pass. |
| Launch at login / healthy actual relogin | **PASS, repaired RC7**. Registration enabled; post-fix user-assisted logout/login produced a new loginwindow, automatically running exact product/helper and successful runtime initialization, without a manual product open/reset/restart by the verifier. | [Post-fix login evidence](softmax-mac-v0/postfix-login-evidence.log) and [details below](#post-fix-login). This closes the previously failing RC6 startup row, not a fresh speech/hub-connectivity test. |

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
- [PR #251](https://github.com/softmax-universe/coglet/pull/251) repaired the native
  termination test's cleanup-observer join, not a new installed RC7 regression;
  independent review and required/native queue checks passed. No new release was
  inferred necessary for that test-only correction.

**Known limitation:** nine historical local `FaceRuntimeWorkerTests` failures
were disclosed by the diagnostic producers and are **not claimed fixed here**.
This physical record does not override those failures or unrelated release gates.
Original runtime fixture/configuration/WAL/ledger and grants were preserved.
The unrelated similarly named Mindister app was not controlled. No audio,
invitation, raw WAL or private runtime configuration was exported.

## Evidence custody

RC7 follow-up custody was independently rehashed and every manifest entry checked
before publication: 21 progress-file hashes and nine update-file hashes matched.
The progress archive SHA-256 is
`bc49dfe95ceac75bd2a9f92e65d40f964b689fa04e8530856852f24131663d8d`;
the installed-update archive SHA-256 is
`8c000337f5353e5ca5e97e7c7112d6a8db7b79500ca87d7328a70f1bfa0fcf8f`.
Published copies additionally redact private recording paths and certificate
subjects; raw recordings remain only on the mini. The [seven-row follow-up
ledger](softmax-mac-v0/rc7-final-ledger.json) retains the physical bounds and
separate report-landing/final-review gates. The RC7 offer and representative
light/dark icon crops were also visually inspected.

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
