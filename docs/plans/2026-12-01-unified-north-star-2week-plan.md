# Unified 2-Week North-Star Execution Plan: Softmax Mac + Baby Bear on Coglet

- **Date:** 2026-12-01 (Updated **2026-12-02 — Steel-Thread First Replan**; Updated **2026-12-04 — Staged Parallelization Unpark**)
- **Target Window:** 2026-12-01 through 2026-12-15
- **Status:** Active Execution Plan (live on `hermes-hub` Aurora board)
- **Cross-linked Design Docs:**
  - `coglet`: [`docs/plan.md`](../plan.md), [`docs/cogent-design/softmax-app.md`](../cogent-design/softmax-app.md), [`docs/adr/0030-softmax-app-surface.md`](../adr/0030-softmax-app-surface.md), [`docs/adr/0031-manage-port-and-filesystem-patches.md`](../adr/0031-manage-port-and-filesystem-patches.md), [`docs/adr/0045-presence-attention-router-wire.md`](../adr/0045-presence-attention-router-wire.md), [`docs/adr/0046-router-peering-and-authority-intersection.md`](../adr/0046-router-peering-and-authority-intersection.md), [`docs/adr/0049-softmax-mac-companion-adapters.md`](../adr/0049-softmax-mac-companion-adapters.md), [`docs/adr/0050-hub-realtime-token.md`](../adr/0050-hub-realtime-token.md), and [`docs/adr/0051-face-authorized-work-handoff.md`](../adr/0051-face-authorized-work-handoff.md).
  - `babybear`: `docs/plans/2026-11-28-coglet-migration-design.md` (M0–M8), `docs/plans/2026-11-30-app-evolution-index.md` ("Don't Build Twice" Wave 1–3), and `docs/plans/2026-11-30-unified-mac-app-coglet-shell-design.md`.

---

## 1. 2026-12-02 Steel-Thread First Replan (Owner-Approved)

By the end of Day 2 (`2026-12-02`), almost the entire Mac platform slice had already landed on `softmax-universe/coglet` `main`:
- **`S1` Realtime Voice (`PR #283`):** Merged (`speech.session`, OpenAI Realtime + Gemini Live, `ADR-0050` ephemeral tokens, `WarmEars`, `played_ms` barge-in).
- **`S2` Screen Perception (`PR #294` + `#312`):** Merged (`ScreenCaptureKit` on-demand capture, `SettleSampler`, Softmax/overlay self-exclusion, `PDFKit` `screen.document`).
- **`S3a` Native Overlay (`PR #293`):** Merged (non-activating `.screenSaver` `NSPanel`, pointer/highlight/pinned card, `<100 ms` `Escape` kill switch).
- **`S5a` Out-of-Process Local Runtime (`PR #280`):** Merged (`Contents/Helpers/cogletd` over private `0600` UDS).
- **Core Wire, Catalogs & Peering (`PR #235`, `#286`, `#292`, `#297`, `#298`, `#303`, `#313`):** Merged (`ADR-0031` `manage.*`, `ADR-0049` catalogs, `ADR-0051` Face work handoff, `ADR-0045`/`0046` `presence.*` + router peering, Unforged dropped for direct CAOS cold path, `M1b.2` memory/retention).
- **Baby Bear Wave 1 Companion UX:** 5 of 6 PRs merged (`#1289`, `#1293`, `#1295`, `#1298`, `#1408`); `#1296`/`#1432` in final merge-train landing.

### What Was Going Wrong & How This Replan Fixes It

1. **Steel-Thread in `Softmax.app` Now — Defer `Baby Bear.app` `M2-C` / `M2-D` Plumbing:**
   - Rather than double-building a second Mac `cogletd` supervisor/journal/lease stack across 7 sequential `babybear` merge-train prefixes (`M2-D P1..P4`) before testing a live conversation, **`Softmax.app` (`apps/softmax-mac`) carries the first live end-to-end daily Coglet vertical slice immediately**.
   - `Baby Bear.app` `M2-C` / `M2-D` / `M3` client plumbing is hard-deferred (`status='scheduled'`, `2026-12-16T00:00:00Z`) until the `Softmax.app` <-> hosted `cogletd` daily loop is proven live.
2. **Move `M1a` (50-Turn Probe) & `M1c` (200-Query Legacy Shadow Mirror) to Post-Live-E2E Cutover Gates:**
   - Legacy-hub parity benchmarking (`M1a` `t_01a2218920c7de4c`, `M1c` `t_01a2218a0b2360f1`) no longer blocks standing up or dogfooding the live Coglet vertical slice; `M1c` is rewired to gate **`M8` (retiring the legacy mini hub)** instead.
3. **Hard-Freeze Escaped Off-Path Cards & Cancel Retired Forks:** *(Historical 2026-12-02 snapshot — Coglet's `2026-12-16T00:00:00Z` calendar deferral below was lifted and retired on `2026-12-04`; see §3.)*
   - Merging `#286`, `#235`, and `#293` had auto-unblocked `p=2–5` cards (`S3b`, `S4a`, `S4b`, `H-private`, `hub conformance`, `ADR-0031 rename sweep`), which consumed worker slots and saturated `coglet-mac` CI runners. All 48 off-path/future (`M4–M8`, `S3b`, `S4a`, `S4b`, `S5b`, `H-private`, `hub conformance`, `M2-C/M2-D`, `M1a/M1c`) cards are now parked in `status='scheduled'` (`deferred=true`, pure `clock` wait until `2026-12-16T00:00:00Z`, where `auto_unblock_dependents` cannot prematurely wake them).
   - The superseded in-process Mac `xcframework` fork (`M2-A` `t_01a224ab66974e3f`, `babybear#1093`, `babybear#1254`) and stuck verification-ceremony loops (`t_01a206030d60a354`, `t_6be22d54d7bf41b2` / `coglet#228`, `t_db881e7bdc584632`) are cancelled/archived.
4. **No Inert-Prefix Micro-Splitting:**
   - Ship each remaining vertical-slice seam as **one cohesive, end-to-end PR** rather than splitting into 4–7 dormant prefixes.

---

## 2. Active Critical Path (Collapsed to 4 Coglet Cards)

| Order | Card ID | Lane / Prio | Scope | Exit Gate |
|---|---|---|---|---|
| **1a (Parallel)** | `t_82e61e224b54408b` | `coglet` / `p=500` | **Steel-Thread Part 1:** Wire `Softmax.app` (`S1` `RealtimeRuntimeBridge` + `S2` `screen.perception` + `S3a` `display.overlay` + `S5a` `Contents/Helpers/cogletd` + `HubTransport` `ADR-0046` peering) to `coglets/face`, `coglets/fast-loop`, and `coglets/memory` so voice turns execute real `screen` / `overlay` / `remember` / `recall` / `ask` routes instead of returning `unavailable`. | Single cohesive PR merged on `coglet` `main` with peered E2E integration test green. |
| **1b (Parallel)** | `t_61080ba639c143a3` | `babybear` / `p=495` | **Finish `M1b.2` Continuation:** Complete final `M1b.2` qualification (`coglet#303` & `#313` already merged; `babybear#1325` in merge train). Superseded parent `t_01a2227414d94696` archived so completion directly unblocks `M1b`. | `t_61080ba639c143a3` done -> auto-unblocks `t_01a221895475b308`. |
| **2** | `t_01a221895475b308` | `coglet` / `p=490` | **`M1b` Hosted Softmax `cogletd` Deployment:** Provision and verify the live hosted Softmax `cogletd` (`router` + `fast-loop` + `memory` coglet fronting `daveey/brain` + subscription-pool LLM gateway) ready for `ADR-0046` peering from `Softmax.app`. | Hosted Softmax `cogletd` live and reachable over `ADR-0046` peering. |
| **3** | `t_c40d19f98d954077` | `coglet` / `p=485` | **Steel-Thread Part 2 (Live Daily Loop E2E):** Peer `Softmax.app` (`Part 1` + `S1`/`S2`/`S3a`/`S5a`) with the live hosted Softmax `cogletd` (`M1b`), verify end-to-end voice + screen context + overlay + durable memory across helper restart, and cut signed `Softmax.app` DMG (`v0.0.1-rc9+`) for David & Rose. | **Live Daily Coglet Loop Working End-to-End on Mac.** |

*(In `babybear`, only `t_4f926e3867404492` / `t_3d5ff071633349ca` at `p=485` remains active to finish landing the final Wave 1 UX PR `#1296`/`#1432`.)*

---

## 3. 2026-12-04 Staged Parallelization (Calendar 2026-12-16 Deferral Lifted)

- **Important Worker Rule:** The `2026-12-16T00:00:00Z` calendar deferral is **LIFTED and RETIRED** by owner decision (`2026-12-04`). Blacksmith cloud CI + `scripts/ci/ci_paths.py` path-skipping + the 80-slot autoscaled worker pool (`worker-a1..a5`) removed the Dec 2 `coglet-mac` runner bottleneck. **Workers MUST NOT re-defer or re-schedule cards to `2026-12-16T00:00:00Z` based on earlier comments or historical plan revisions.**
- **Active Critical Path (`p=450–490`):** `M1b` (`t_01a221895475b308`) -> `Steel-Thread Part 2` (`t_c40d19f98d954077`); `M3` router promotion/probation (`t_71551739115a42a6`) -> `M3/Factory E2E` (`t_39ddbde4090a440f`).
- **Wave 1 — Active Parallel Disjoint Tracks (`p=300`, running now):** `S3b` JSC/Metal overlay (`t_96c55dba4fad4e73`, PR #307), `S4a` Chrome MV3 bridge (`t_97df5797bcec47e7`, PR #306), `S4b` `SoftmaxMCPHost` (`t_6e15e1311ae34dee`, PR #309), `Observatory` live `manage.*` & presence stream (`t_53a94b228b724b09`), and `H-private` positives (`t_01a20d98a8bca347`, PR #305).
- **Wave 2 — Sequenced via `card_dependencies` Behind Contending Seams:** `hub reference + mock conformance` (`t_01a2084063ee0c84`, gated on `t_71551739115a42a6`), and `ADR-0031` downstream rename sweep (`t_01a2104f2645e713`, PR #304, gated on `M3` + `S3b` + `S4a` + `S4b` to avoid repo-wide merge-queue conflict churn).
- **Wave 3 — Structurally Gated Downstream Milestones & Settled Decisions:**
  - `Face authorized work follow-up` (`t_a55c232a242643a0`): Owner selected **Option B** — target the `ADR-0049` companion adapters (`S4a` `browser.*`, `S4b` `mcp.*`, `S5b` `macos.step`) once `S4a` and `S4b` land (`depends_on: [t_97df5797bcec47e7, t_6e15e1311ae34dee]`).
  - `softmax-mac S5b` (`t_bcbe02dfb5974fb4`) & `Sparkle RC7+ handoff check on Mac mini` (`t_3c278d6d804c4434`): structurally gated on `Steel-Thread Part 2` (`t_c40d19f98d954077`).
  - `ADR-0049 real-Mac physical acceptance S1–S5` (`t_7012ae22e63849b1`): structurally gated on `S3b` + `S4a` + `S4b` + `S5b`.
- **`Baby Bear.app` Client Plumbing & Cutover Parity (Phase 2 — Post-Steel-Thread):** `M2-C` / `M2-D` (`t_01a224ad0d680b10`, `t_01a224f0331cbe92`, `t_01a224ad2eb36946`, `P1..P4`, draft `babybear#1351`/`#1476`/`#1477`), `Baby Bear.app` `M3` (`t_01a2218b513e5dee`), `M1a`/`M1c` legacy-hub parity gates (`t_bc6322d834dc4f82`, `t_01a2218920c7de4c`, `t_01a2218a0b2360f1` — rewired onto `M8`), iOS pod cutover (`t_01a211fcd5927efb`), EO1/Go pods (`t_01a2084b46c24afb`, `t_01a2084de566df86`), and `M4`–`M8`.
- **Cancelled / Retired:** In-process Mac `xcframework` fork (`M2-A` `t_01a224ab66974e3f`, `t_01a2297376c055a6`, `t_01a22a4e5ca4f0bf`, `t_ef1d3dbfd670407e`, closed `babybear#1093` & `#1254`), Unforged integration (`PR #298`), stuck RC7/acoustic/R3 ceremony loops (`t_01a206030d60a354`, `t_6be22d54d7bf41b2` / `coglet#228`, `t_db881e7bdc584632`).
