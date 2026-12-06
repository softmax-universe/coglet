# ADR-0049 real-Mac acceptance attempt — 2026-12-06

## Verdict: incomplete; S1–S5 are not accepted

This report records an actual installed-Mac attempt for card
`t_7012ae22e63849b1`, after the owner answered “Mac ready — start acceptance”.
It is not an end-to-end PASS or a replacement for the outstanding physical
checks. The narrower RC6/RC7 shell proofs in
[the earlier acceptance report](softmax-mac-v0.md) and PRs
[#261](https://github.com/softmax-universe/coglet/pull/261) and
[#265](https://github.com/softmax-universe/coglet/pull/265) remain separate.

Requirements: [ADR-0049](../adr/0049-softmax-mac-companion-adapters.md),
[architecture §4](../design/softmax-mac-companion-architecture.md#4-vertical-slice-roadmap-and-acceptance-gates),
and [the app's physical checklist](../../apps/softmax-mac/README.md#real-mac-acceptance-checklist-not-proven-by-ci).

## Host, candidate and scope

- Host: designated `mini`; hardware identifier `Mac18,5`.
- macOS: `27.2.1`, build `26B131`; one `3440 × 1440` display reported.
- The console was logged into the existing owner account, not a clean acceptance
  account. User names and unrelated application content are omitted.
- Installed path: `/Applications/Softmax.app`, bundle `com.softmax.app`.
- Candidate: `0.0.1-rc12`, `CFBundleVersion=475`, source
  `5f5d57dc53e12e20ea7e577c56f82056188637ba`.
- [Published release](https://github.com/softmax-universe/coglet/releases/tag/softmax-mac-v0.0.1-rc12);
  [producer run](https://github.com/softmax-universe/coglet/actions/runs/47655642266).
  Producer archive verification is not a physical-session result.
- Binding: Right Option, as reported by the installed status UI. No physical PTT
  turn or acoustic measurement was performed in this attempt. Input/output audio
  devices were not measured; no speaker/headphone acceptance is claimed.
- Existing installed guest: model-free fixture, version `1.0`, subscribing to
  `speech.end`, requiring `speech.speak_chunk`, with `audio.mic` and
  `audio.speaker` exclusive outputs. This is not a provisioned S1–S5 acceptance
  guest and does not demonstrate admission of companion operations.

## Directly observed results

### Signed-DMG installation subset

The cached public DMG SHA-256 was checked against the release handoff:
`707987a2258dff6f8c60e1229791d93ccfeb99b5895c0b86169a231315a023ff`.
A private read-only mount was used. On the mounted app:

- `codesign --verify --deep --strict`: exit 0.
- `spctl --assess --type execute --verbose=2`: exit 0,
  `accepted`, `source=Notarized Developer ID`.
- `xcrun stapler validate`: exit 0, validation successful.
- Actual mounted bundle build readback: `475`.

The exact prior product PID `51885` was gracefully terminated through
`NSRunningApplication`; the old RC9/build412 app was retained in the private
release cache. `ditto` installed RC12 at the same system Applications path.
Strict deep signature verification on the installed app exited 0; installed
version/build read back as `0.0.1-rc12` / `475`. Launch created product PID
`14809` and bundled helper PID `14829`. The separate legacy user-Applications
app, PID `7138`, was neither terminated nor replaced. The DMG was detached.

This proves an existing-account manual signed-DMG installation and launch. It
proves neither clean-account first launch nor a Sparkle upgrade.

### Idle helper crash and native Restart subset

At `19:35:44Z`, the running product's exact child `14829`, executing
`/Applications/Softmax.app/Contents/Helpers/cogletd`, received `SIGKILL`.
No audio was playing and no overlay was active.

The first recorded AX observation, sampled `443 ms` after the signal, showed:

> Runtime: error
>
> Runtime helper exited unexpectedly; use Restart runtime

The original app PID `14809` survived. The killed helper was absent from the
process readback. This sample is an observation time, not a measured crash
notification latency or a guarantee of zero automatic respawns over time.

The actual installed Coglets → Restart runtime button was then pressed.
The UI passed through `Runtime: stopped` and returned to `Runtime: running`;
its error message disappeared. A fresh bundled child PID `23685` was observed
under the same surviving app PID `14809` at `19:35:59Z`.

This demonstrates idle helper isolation and operator-initiated recovery. It
DOES NOT demonstrate cessation of active audio/overlays, provider history
truncation, or recovery of an active S1–S5 session. The installed UI also retained
stale copy saying “Process-fatal faults are not isolated”; that copy is not used
as evidence against the actual observed process boundary.

### Provider-readiness failure, without audio

At `19:37:10Z`, installed Audio settings reported `Microphone: granted`.
The Hub UI reported `Router offline` for its saved `Acceptance dev router`.
Each cloud route was selected through the real native radio group, with its
selection read back:

| Preferred route | Observed active route | Observed fallback |
|---|---|---|
| OpenAI Realtime | On-device Mac speech | `token unavailable` |
| Gemini Live | On-device Mac speech | `token unavailable` |

The original On-device Mac speech selection was restored and read back; the
fallback message disappeared. No PTT audio was captured. These observations
show honest unavailable-token UI, not a real provider round-trip, acoustic
local fallback, warm/cold latency, or a network drop during an established turn.

## Full proof matrix — still outstanding

`NOT RUN` means no physical claim was established, not a passed source/CI test.

| Slice | Required physical proof | This attempt |
|---|---|---|
| S1 | OpenAI Realtime PTT round-trip | NOT RUN: saved router offline; token unavailable |
| S1 | Gemini Live PTT round-trip | NOT RUN: saved router offline; token unavailable |
| S1 | WarmEars warm vs cold key-up → first-audio latency | NOT RUN; no audio timings |
| S1 | Speakers and headphones AEC/barge-in; provider truncation at `played_ms` | NOT RUN |
| S1 | Established-turn offline drop with honest local speech/text fallback | NOT RUN; token-readiness failure is narrower |
| S2 | Explicit Screen Recording TCC opt-in | NOT RUN; no OS grant changed |
| S2 | Active-window/display capture with zero Softmax UI pixels | NOT RUN; no frame captured |
| S2 | SettleSampler during scrolling | NOT RUN |
| S2 | Private-browser/password-manager redaction | NOT RUN |
| S2 | `screen.document` PDFKit extraction | NOT RUN |
| S3 | Pointer flight and region highlight | NOT RUN |
| S3 | Pinned-card click returning `overlay.action` | NOT RUN |
| S3 | JSC → Core Animation sketch paced to actual speech | NOT RUN |
| S3 | JSC → Metal interactive 3D orbit | NOT RUN |
| S3 | AX scroll-following | NOT RUN |
| S3 | Global Escape instant clear | NOT RUN |
| S3 | Reduce Motion static fallback | NOT RUN |
| S4 | Canonical Chrome extension/host opt-in and signed-in task tab group | NOT RUN |
| S4 | Toolbar Stop kill switch and password-field redaction | NOT RUN |
| S4 | Composio `mcp.call` read/draft | NOT RUN |
| S4 | Person-confirmed `mcp.write_call` and secret-scrubbed logs | NOT RUN; no external write |
| S5 | Active-session helper kill stops audio/overlays; Restart | NOT RUN in full; idle subset above only |
| S5 | `macos.step` consent and global Escape abort | NOT RUN; no consent bypass |
| S5 | Clean-account nested-signed notarized DMG installation | NOT RUN in full; existing-account subset above only |
| S5 | Sparkle EdDSA upgrade deferral during active audio | NOT RUN; manual installation is not an upgrade |

Every item in the linked README physical checklist also remains outstanding for
RC12 in this attempt: separate permission denial/grant/revocation, Right/Left
Option and both-Option behavior, short/120-second capture bounds, hotkey
persistence/reset/toggle/autorepeat, actual playback barge-in, device changes,
sleep/wake, secure-input/tap interruption, quit during capture, and sound-cue /
recording-indicator behavior. A displayed existing microphone grant is not a
fresh permission-path proof.

### Unestablished qualification prerequisites

The following ADR/architecture prerequisites are also NOT ESTABLISHED by this
attempt. Some require automated/native qualification as well as physical
observations; they are not silently counted as passed source tests here:

- S1: WarmEars TTL/no-microphone prewarming, separate provider-specific cloud
  screen-egress consent/refusal, actual timing diagnostics and async handoff cues.
- S2: on-demand-only capture, owner-scoped handles/no raw pixels on CBOR,
  expiry/revocation purge, document byte/page bounds and folder permissions, and
  refusal of cloud egress without separate consent.
- S3: zero-JS `marks_v1`, barge-in pause, worker network/filesystem isolation,
  watchdog/RSS containment, and geometry/coordinate bounds.
- S4: private authenticated UDS, pinned browser identities/origins, sensitive
  browser-action refusal and mandatory `browser.commit` person confirmation;
  MCP host-pinned classification, unknown/schema-changed tool refusal and
  explicit multi-account selection.
- S5: clean WAL cutover preserving the embedded archive, sole helper WAL
  ownership and catalog/profile fences, per-step consent with no session waiver,
  self-target refusal, allowlist-only scripting, and entitlement inspection
  restricting `allow-jit` to `SoftmaxOverlayWorker`.

## Blockers and next acceptance boundary

1. The saved router is offline. Both native cloud selectors actually returned
   `token unavailable`. Real provider acceptance requires an approved reachable
   enrollment/token service and a compatible admitted guest; no provider key
   should be pasted into chat or substituted for the normal token boundary.
2. The current installed fixture has only the local speech path described above.
   Admission and explicit opt-in for screen/overlay/browser/macOS operations must
   be provisioned through their supported paths, without rewriting a live WAL,
   borrowing grants, or replacing tests with a standalone mock/component harness.
3. Installed Coglets UI reported local MCP disabled and “Managed OAuth connections
   are not available.” That is not Composio acceptance. The production managed
   bridge and designated test account/operation must be available before the
   required read/draft and person-confirmed write can be attempted.
4. Prior read-only preflight found no canonical Chrome extension installation in
   standard profile Extensions directories. This attempt did not install one or
   repeat that inventory. Use the approved canonical distribution and trust pins;
   no sideload or trust weakening was performed.
5. The owner account was active, not a clean acceptance account. Clean-account
   login, physical speech/listening and headphone switching, OS grants, and each
   mandatory person confirmation remain separate attended steps.
6. Earlier old-key Sparkle RC7 → RC9 evidence cannot establish RC12-era active-audio
   deferral after the authorized signing-key rotation. Use a compatible normally
   signed successor and the supported update path, not a feed/signature bypass.

## Evidence custody and report limitations

Card comment `43980` records the observed installation and partial results.
The original observation JSON is retained privately on `mini` under
`~/Library/Caches/softmax-physical-acceptance-2026-12-06/`:
`idle-helper-kill.json`, `idle-helper-restart.json`, `provider-readiness.json`.

The home-path-redacted aggregate of those exact records is also card attachment
`1274`, `softmax-physical-2026-12-06-partial.json.gz`:

- gzip SHA-256: `fc77e64618d86f9d88700249608b5df12e8d890a8cb06a87cf3b491d9290d7be`
- uncompressed JSON SHA-256: `dc8b44e70bad55bc7fbb8396a1af27e1ebe4c41f5dd17b62b86fd11b41b10c35`

No room PCM, private-window pixels, provider credentials, OAuth values, or WAL
contents are included. Tool-transcript installation receipts are summarized
above; they are not part of that three-record aggregate. No source test result,
producer receipt, older report, UI label, or successful shell exit is promoted
to an unperformed physical proof. This card must remain open for the missing
S1–S5 tests; review/CI of this report alone cannot close physical acceptance.
