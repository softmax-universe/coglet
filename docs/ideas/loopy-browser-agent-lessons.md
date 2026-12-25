---
status: in-progress
priority: high
issue: 346
source: softmax-universe/loopy
created: 2026-12-03
---

# Browser Adapter Lessons from Loopy

- **Tracking issue:** [#346](https://github.com/softmax-universe/coglet/issues/346)
- **Reference repo:** `softmax-universe/loopy` at `8f7c047` (`extension/loopy_chrome/`, `benchmark/src/bin/browser_ext.rs`, `crates/superego/`)
- **Coglet target:** ADR-0049 slice S4a, the signed Chromium companion
  ([design §2.4](../design/softmax-mac-companion-architecture.md#24-chrome-native-messaging-bridge-browsercontrol--browsersensitive),
  [spec](../../spec/capabilities/browser-mcp-macos.md), draft PR #306)

## Problem / Motivation

Loopy is a working Manifest V3 browser assistant: a side panel, an in-page
command bar, one-way live voice, an on-device WebAssembly policy, and a backend
that records every episode and trains new policies from them. Coglet's browser
adapter is still a draft. Running Loopy end to end on 2026-12-03 showed four
things Coglet's design does not yet cover, and three that confirm choices
Coglet already made.

The run that exposed them: two requests ("remove the labels from the left
pane", "delete the top 10 emails") each ended `NotFulfilled` with zero steps.
The only trace was a page screenshot. The cause was a revoked OpenRouter key
(`401 User not found`), but nothing in the episode, the UI, or `/health`
(which returned `{"ok":true}`) said so. Finding it took reading the backend
source and probing the provider directly.

## Proposed Design

### 1. Typed terminal reason for every browser task, including zero-step ones

Shipped: runtime-local terminal metadata and deterministic zero-step coverage.
Frozen intent/speech wire schemas do not yet carry this enum; extension/card
rendering and items 2–5 below remain proposals, not claims of shipped UI.

`browser.batch` already returns `stop: done | error | dialog | navigated`, but
that only exists once a batch runs. A task that fails before its first
`browser.*` operation (inference unavailable, credential rejected, budget
exhausted, policy refused, grant missing) currently has no defined outcome on
the browser surface.

- Every browser task ends with a typed reason the user sees in the task's
  Softmax card and in the extension: `completed`, `stopped_by_user`,
  `refused` (barrier or consent), `inference_unavailable`,
  `credential_rejected`, `budget_exhausted`, `no_progress`.
- `credential_rejected` and `inference_unavailable` name the provider route,
  never the secret.
- A task with zero admitted operations MUST NOT end silently.

### 2. Health means the task can run

Loopy's `/health` checks only that the process is listening. Coglet's browser
health (and the companion's status surface) should report each dependency a
task needs: native host connected, extension connected, origin grant present,
and inference route reachable with a valid credential (a cheap authenticated
probe, cached for a short interval). A degraded dependency shows before the
user types a request, not after.

### 3. In-browser observation and steering surface

Coglet's design puts consent on a native Softmax card and Stop on the toolbar.
Loopy shows that users also want, inside the browser:

- a live transcript of the task (each step, its target, and its outcome),
- mid-task correction ("no, the other inbox", "instead, archive them") that
  steers the running task rather than starting a new one,
- a keyboard-summoned command bar and push-to-talk voice.

Proposal: an optional Chrome side panel in the companion extension that shows
the transcript and accepts corrections, which travel to the coglet as typed
`browser.correction` events. It carries no authority: it cannot approve a
`browser.commit` (consent stays on the native card) and it cannot start a task
without a host `task.begin`. Stop in the panel is the same `Kill` as the
toolbar.

### 4. A browser story for the hosted-runtime placement

[App integration](../cogent-design/app-integration.md) allows a coglet to run
on Softmax infrastructure, but the browser adapter is defined only for a local
`cogletd` over a `0600` UDS. Loopy supports a shared team backend over `wss://`
with a bearer token, which teams used for zero-install setup.

Proposal: keep the UDS/no-loopback rule on the Mac and add a hosted placement
in which `Softmax.app` (not the extension) holds one outbound authenticated
connection to the hub and relays adapter messages. The extension never opens a
network socket to a runtime, and the consent card stays local.

### 5. Browser episodes as learning data, with frame handles

Loopy records each episode (request, traces, samples, outcome) and its Factory
trains new policies from verified episodes. Coglet's trace and replay design
can feed the fast loop the same way. Loopy inlines raw JPEG bytes as JSON
integer arrays, which makes each episode 6 to 14 MB. Coglet's private
expiring frame handles are the right shape: episodes should reference frames
by `frame_id` and `sha256`, and retention of the underlying pixels should be a
separate, owner-controlled policy.

## Confirmed by counterexample (keep as is)

Loopy does each of these differently, and each is a gap there:

| Coglet choice | What Loopy does | Why Coglet's choice holds |
|---|---|---|
| Sensitive-effect barrier runs in the extension's isolated-world executor before every step | The backend's Superego gate holds irreversible actions, but the content-script executor clicks, types, and submits (including `Enter` → `requestSubmit`) whatever it receives; secret-field detection is used only to redact snapshots | A bug or bypass in the policy or backend reaches the page unchecked |
| Per-origin optional host permissions, no `debugger` | `<all_urls>` host permission plus `debugger` | Broad install warning, Web Store review risk, larger blast radius |
| Native Messaging to a signed helper over a `0600` UDS | WebSocket on `127.0.0.1:8791`, no token by default, any `http://localhost:*` origin accepted | Any local page or dev server can drive the backend |

These need no change to Coglet. They are listed so future reviews do not
relax them for setup convenience.

## What Not to Take

- Loopy's checked-in prebuilt WebAssembly and policy blob are a good
  zero-build developer path, but release builds must not carry development
  extension IDs or unsigned artifacts (spec §1).
- Do not let the side panel or voice path approve sensitive effects.
- Loopy runs policy-authored JavaScript only in sandboxes with no page access
  (a Boa interpreter with loop and recursion limits in the backend, and an MV3
  sandbox page). That fits Coglet's no-`browser.eval` rule because the script
  never touches the page DOM. It is not a reason to add page-world evaluation.

## Acceptance Criteria

- [ ] The browser spec defines a typed terminal reason for every task, and a
      fixture covers a task that ends with zero admitted operations because the
      inference credential is rejected; the user-visible card names the reason.
- [ ] Companion browser health reports native host, extension, origin grant,
      and inference-route status; a test shows a revoked credential reported as
      degraded before any task starts.
- [x] If adopted: the side panel's corrections arrive as typed events, and a
      test shows the panel cannot approve a `browser.commit` or begin a task.
      (`coglet-hub` `browser::correction`; tests in
      `crates/coglet-hub/tests/browser_correction.rs`. Item 3, #346.)
- [ ] If adopted: an ADR or spec amendment defines the hosted placement with
      the extension never opening a runtime socket.
- [x] Browser episode traces reference frames by handle; a test shows no raw
      pixels in a persisted episode. (`coglet-hub` `browser::episode`, same test
      file. Item 5, #346.)

## Implementation Status

- Items 1 and 2 landed in PRs #784 and #783 (runtime-local terminal reasons
  and dependency health). Extension/card rendering remains separate.
- Item 3: `browser::correction` parses a closed `browser.correction` /
  `browser.panel_stop` wire. A correction yields steering text only, requires a
  host-begun task (`CorrectionGate::begin_task`, never reachable from the panel),
  and cannot resume a stopped task. Panel Stop is the same `Kill` as the toolbar.
  The extension side panel UI itself is not built yet.
- Item 5: `browser::episode` stores `FrameRef {frame_id, sha256, mime, size}` and
  refuses any inline pixel payload (closed schema plus a size bound). Pixel
  retention stays a separate owner policy; this adds no retention.
- Companion health criterion (unchecked): `browser_health_revoked_credential_degraded_before_task`
  (`cargo test --locked -p coglet-hub --test browser_health`) shows the library
  reporting a revoked credential as degraded, with a fixture probe and dependency
  statuses supplied by the test. Nothing in `coglet-hub/src` calls
  `browser_health` outside its own module, and no real authenticated probe
  implements `AuthenticatedRouteProbe` there, so the companion does not report
  this yet.
- A browser session start refused with HTTP 401 or 403 now shows
  `credential_rejected` and the provider route in the Mac app's browser-work
  status. It reports a failed start, not idle health, so the criterion stays
  unchecked.
- Item 4 (hosted placement) remains open, so the status stays `in-progress`.
