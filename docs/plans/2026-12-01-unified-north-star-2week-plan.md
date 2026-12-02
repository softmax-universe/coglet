# Unified 2-Week North-Star Execution Plan: Softmax Mac + Baby Bear on Coglet

- **Date:** 2026-12-01 (Strategic Reset — Track 4)
- **Target Window:** 2026-12-01 through 2026-12-15 (14 days)
- **Status:** Active Execution Plan (live on `hermes-hub` Aurora board)
- **Cross-linked Design Docs:**
  - `coglet`: [`docs/plan.md`](../plan.md), [`docs/design/softmax-app.md`](../design/softmax-app.md), [`docs/adr/0030-softmax-app-surface.md`](../adr/0030-softmax-app-surface.md), [`docs/adr/0031-manage-port-and-filesystem-patches.md`](../adr/0031-manage-port-and-filesystem-patches.md), [`docs/adr/0045-presence-attention-router-wire.md`](../adr/0045-presence-attention-router-wire.md), [`docs/adr/0046-router-peering-and-authority-intersection.md`](../adr/0046-router-peering-and-authority-intersection.md), `ADR-0049` (PR `#276` — Softmax Mac companion adapters & helper-process isolation), and `docs/design/softmax-mac-companion-architecture.md` (PR `#276`).
  - `babybear`: `docs/plans/2026-11-28-coglet-migration-design.md` (M0–M8), `docs/plans/2026-11-30-app-evolution-index.md` ("Don't Build Twice" Wave 1–3), and `docs/plans/2026-11-30-unified-mac-app-coglet-shell-design.md`.

---

## 1. North-Star Milestone (Day 14: 2026-12-15)

> **First live, daily-usable `Softmax.app` / Baby Bear vertical slice running end-to-end on Coglet for David & Rose:**
> 1. **Live Realtime Voice (`S1`)** — OpenAI Realtime + Gemini Live over `speech.session` (`FaceAudioKit`, `WarmEars` idle TTL, instant local barge-in, heard-only truncation, Face tool routing).
> 2. **Bundled Out-of-Process Local Runtime (`S5a`)** — `Contents/Helpers/cogletd` over a private `0600` Unix domain socket, establishing **one** shared Mac runtime boundary for both `Softmax.app` and `Baby Bear.app`.
> 3. **On-Demand Screen Perception (`S2`)** — `ScreenCaptureKit` (`screen.capture`, `screen.active_window`, `screen.document`), Softmax self-window exclusion, `SettleSampler`, private frame handles (zero raw pixels on CBOR wire).
> 4. **Lightweight Native Overlay (`S3a`)** — non-activating `.screenSaver`-level `NSPanel` for pointer/highlight/pinned card + global `Escape` kill switch.
> 5. **1–2 Real Domain Coglets Running Daily** — `memory` + fast-loop conversation (`M1b`/`M1c` on Softmax `cogletd`) plus daily Companion surface UX (Baby Bear Wave 1 Swift PRs `#1289–#1298` / `#1397`: native `Today` Morning Brief, Rose Workshop owner quarantine, honest `"Don't remember"` copy) connected over `ADR-0031` / `ADR-0045` / `ADR-0046` peering.

---

## 2. Eliminating the 3-Way Split

Prior to 2026-12-01, **125+ open product cards** were competing across three uncoordinated fronts and fighting over the same macOS CI runners (`bb-mac` / `coglet-mac`) and `apps/softmax-mac` surface:

| Legacy Front | Open Cards (Before Reset) | Why It Stalled Daily Delivery | Unified Resolution |
|---|---|---|---|
| **1. Legacy Baby Bear** (Python hub, retention, ring, burn-down, phone capture, `bb-sim`) | ~76 cards (priorities `30–1000` in `babybear`) | Preempted all Coglet work (`p=1000` retention & `p=30–100` bugs sat above `p=0` M1–M3 cards) and saturated Mac merge-train runners. | **Freeze non-crash legacy hub work.** Land only already-built **Wave 1 native Swift Companion UX PRs** (`#1290`, `#1292`, `#1295`, `#1296`, `#1298`, `#1397`; `#1289` & `#1293` already merged) plus live-outage/freeze stability. Demote all other legacy cards to `p=1–15` and defer until `2026-12-16`. |
| **2. Baby Bear on Coglet (`M1–M8`)** | ~35 cards (mostly `p=0` or mis-filed in `games` lane, outside `leases.py` priority lanes) | `M2-A` (`t_01a224ab66974e3f`) and `M2-D` (`t_01a224ad2eb36946`) were building a second Mac WAMR host (porting iOS's in-process `PodCoglet` xcframework to Mac) while `M1a` had a dead dependency on superseded card `t_b2114c4ea0874a29`. | **Move active M1–M3 cards to `babybear` at `p=425–480`.** Cancel dead card `t_b2114c4ea0874a29` and unwire it from `M1a`. **Converge `M2`/`M2-D` onto `S5a`'s bundled `Contents/Helpers/cogletd`** (`t_8738ca9c1fdc4dce`), parking the competing `M2-A` xcframework fork (`PR #1093`) until post-North-Star. Defer `M4.x–M8`. |
| **3. Softmax Mac (`ADR-0049` `S1–S5b`) & Coglet Core** | ~28 cards (mostly `p=0–20` in `default`/`games`; only 1 card in `coglet` lane!) | `leases.py` prioritizes `('babybear', 'coglet', 'askeve', 'research')` lanes over `default`/`games`. Critical-path `S1`/`S5a`/`S2`/`S3a`/`ADR-0031`/peering cards were sitting in `default`/`games` at `p=0–20`, outranked by Observatory (`p=30`), M3/Factory E2E (`p=60`), and iOS pod cutover (`p=1000`). | **Move all critical-path Coglet & Softmax Mac cards into `lane = 'coglet'` at `p=450–500`.** Keep strictly `S1`, `S5a`, `S2`, `S3a`, `ADR-0049` catalogs (`PR #286`), `ADR-0031` core (`PR #235`), `ADR-0045`/`0046` peering, R3 CI deflake, and RC7 daily fixes on the active path. Park `S3b`, `S4a`, `S4b`, `S5b`, Observatory polish, iOS App Store Phase 1+, and extra ADRs until `2026-12-16`. |

### Architectural Convergence Rules (No Double-Building)

1. **One Mac Coglet Runtime (`S5a` `Contents/Helpers/cogletd`):** Both `Softmax.app` and `Baby Bear.app` adopt the byte-framed `0600` Unix-socket `SurfaceTransport` to bundled `Contents/Helpers/cogletd` (`coglet` PR `#280`), giving OS-level crash containment (`SIGSEGV`/OOM in WAMR cannot kill the UI app) and eliminating the parallel in-process Mac `PodCoglet` xcframework build (`M2-A` / `babybear` PR `#1093`).
2. **One Voice/Audio Stack (`FaceAudioKit` + `S1` `speech.session`):** `S1` (`coglet` PR `#283`) implements dual-provider OpenAI Realtime + Gemini Live over `surfaces/face-mac/` (`FaceAudioKit`, 24 kHz VoiceProcessingIO/AEC). Baby Bear `M3` (`t_01a2218b513e5dee`) reuses this exact `speech.session` + `FaceAudioKit` stack instead of building a second Mac Realtime client.
3. **Zero Mac CI Runner Contention:** During Days 1–14:
   - `coglet` Mac runners prioritize strictly: `PR #281`–`#286`, `PR #280` (`S5a`), `PR #283` (`S1`), `PR #235` (`ADR-0031`), `S2`, and `S3a`.
   - `babybear` Mac runners prioritize strictly: Wave 1 Companion UX (`#1290`, `#1292`, `#1295`, `#1296`, `#1298`, `#1397`), `M1a`/`M1b`/`M2-C` landing PRs (`#1324`, `#1278`, `#1303`, `#1351`), and the Mac freeze fix (`#1306`).
   - Non-critical `babybear` legacy PRs, `bb-sim` suites, phone-capture steps, and `M2-A`/`PR #1093` do not enqueue fresh Mac validation runs until Day 15.
4. **No Unforged Layer for Coglet (Direct CAOS Cold Path):** Coglet drops Unforged integration (`ADR-0042` withdrawn; Unforged Stage 2 `t_01a21c4b5645783f` and Baby Bear M7 Unforged cutover `t_01a2218bc911bf01` retired). Devices stay on `cogletd` + WAMR + `ADR-0031` plain files, router storage stays on `coglet-hub` (SQLite + `coglet-fs` SHA-256 CAS + iroh QUIC), and future hosted cold-path replays, forks, and factory gates target **CAOS directly** without Unforged in the middle (`docs/plan.md`).

---

## 3. Sequenced 2-Week Critical Path (Days 1–14)

### Phase A — Unblock Runtime, Catalogs, Voice & Companion UX (Days 1–5: Dec 1–5)

| Track | Card ID | Lane / Prio | Scope & Linked PRs | Exit Gate |
|---|---|---|---|---|
| **CI / Runtime Blocker** | `t_db881e7bdc584632` | `coglet` / `p=500` | Deflake R3 live CI acquisition (`coglet` PR `#289` / root fix) without weakening zero-skip qualification. | Green R3 CI unblocks `S5a` (`PR #280`). |
| **S1 Realtime Voice** | `t_70d4b42c814d4a58` | `coglet` / `p=500` | Dual-provider `speech.session` (OpenAI Realtime + Gemini Live, `WarmEars`, `played_ms` barge-in, Face tool routing) — `coglet` PR `#283`. | `SpeechSessionProviderTests` green; PR `#283` merged. |
| **ADR-0049 Catalogs** | `t_24be31fb95aa4ebc` | `coglet` / `p=495` | Land `coglet` PR `#286` (currently queued pos 5, all 8 required checks green) + `PR #276` docs. | `PR #286` merged -> auto-unblocks `S2` & `S3a`. |
| **S5a Helper `cogletd`** | `t_8738ca9c1fdc4dce` | `coglet` / `p=490` | Move local WAMR runtime out-of-process to `Contents/Helpers/cogletd` (`coglet` PR `#280`, reviewed). | `HelperCrashRecoveryTests` green; `PR #280` merged -> auto-unblocks `M2-D`/`M2`. |
| **ADR-0031 Core** | `t_01a2104f04bd501f` / `t_865ee5ba24944b30` | `coglet` / `p=485` | Land `coglet` PR `#235` (`manage.*` signed filesystem patches; queued pos 8, all 8 required checks green). | `PR #235` merged -> auto-unblocks `ADR-0045`/`0046` peering. |
| **Wave 1 Companion UX** | `t_4f926e3867404492` | `babybear` / `p=485` | Review & `bb-land` the 6 already-open green Wave 1 Swift PRs (`#1290`, `#1292`, `#1295`, `#1296`, `#1298`, `#1397`; `#1289` & `#1293` already on `main`). | David & Rose have native `Today`, Workshop owner quarantine, `"Don't remember"`, and clean nav. |
| **RC7 Daily Fixes** | `t_29d2170e74aa4939`, `t_18f3867c8a7f4065`, `t_9765cac4eda5408c`, `t_01a206030d60a354`, `t_01a20fa70fad638c` | `coglet` / `p=450–460` | Land already-clean Softmax Mac RC7 fixes (`PR #285`, `#284`, `#282`, `#281`, `#151`). | Zero false `Needs attention`, honest Hub popover state, clean Sparkle quit. |
| **M1b / M1a Unblockers** | `t_ce49a59d37a543ec`, `t_c65e154058724ebe`, `t_c3dde06aeb7c4148`, `t_09b5abeb7a134fb6` | `babybear` / `p=440–480` | Land queued Baby Bear Coglet prerequisites (`bb#1324`, `bb#1278`, `bb#1303`, `bb#1351`). | Unblocks `M1b.2`, `M1a.0`, and `M2-C` without dead dependencies. |

### Phase B — Screen Perception, Peering, Overlay & Domain Coglets (Days 6–10: Dec 6–10)

| Track | Card ID | Lane / Prio | Scope | Exit Gate |
|---|---|---|---|---|
| **S2 Screen Perception** | `t_d0c24f3d8cff487e` | `coglet` / `p=480` | `ScreenCaptureKit` on-demand capture, Softmax self-window exclusion, `SettleSampler`, private frame handle store, `PDFKit` `screen.document`. | `ScreenCaptureExclusionTests` green; voice + screen turn works end-to-end. |
| **Peering & Presence** | `t_c39e5a7093cd468d` | `coglet` / `p=475` | Implement `presence.*` and router peering (`ADR-0045` / `ADR-0046`) in runtime and router. | Softmax Mac `cogletd` peers cleanly with hosted Softmax `cogletd`. |
| **S3a Native Overlay** | `t_bb8e0f5a8ecf4a2f` | `coglet` / `p=470` | Transparent non-activating `.screenSaver` `NSPanel`, pointer/highlight/pinned card, instant `Escape` kill switch (no 3D/Metal `S3b` yet). | Overlay renders on real Mac, excluded from `ScreenCaptureKit`, `Escape` clears in `<100 ms`. |
| **M1b Memory + Host** | `t_61080ba639c143a3`, `t_01a2227414d94696`, `t_01a221895475b308` | `babybear` / `p=465–475` | Finish `M1b.2` scoped memory (`ADR-0048`) + deploy hosted Softmax `cogletd` fast-loop runner. | Domain Coglet #1 (`memory` + fast-loop conversation) live on Softmax `cogletd` with 10-turn deterministic replay. |
| **M1a / M1c Parity** | `t_bc6322d834dc4f82`, `t_01a2218920c7de4c`, `t_01a2218a0b2360f1` | `babybear` / `p=445–455` | 50-turn latency baseline + shadow transcript mirror parity check. | Voice/answer latency & parity meet M1c gate. |

### Phase C — Daily End-to-End Integration for David & Rose (Days 11–14: Dec 11–15)

| Track | Card ID | Lane / Prio | Scope | Exit Gate |
|---|---|---|---|---|
| **M2 Converged Host + Bear Face** | `t_01a224ad0d680b10`, `t_01a224f0331cbe92`, `t_01a224ad2eb36946`, `t_01a2218a5b8e1f6b` | `babybear` / `p=430–435` | Wire `M2-C` bear-face adapter + `M2-D` coordinator over `S5a`'s `Contents/Helpers/cogletd` socket. | Single Mac `cogletd` drives avatar + speech state with `<1 s` kill fencing. |
| **M3 Voice + Daily Loop Cutover** | `t_01a2218b513e5dee` | `babybear` / `p=425` | Connect `S1` Realtime voice + `S2` screen perception + `S5a` `cogletd` to hosted Softmax `cogletd` running Domain Coglets (`memory` + `today`/household conversation). | **North-Star Achieved:** David & Rose run the live daily Mac companion loop on Coglet (PTT Realtime voice + on-demand screen context + out-of-process `cogletd` + live daily domain coglets + Wave 1 `Today`/Workshop UX) with 48 h clean soak. |

---

## 4. Explicitly Deferred / Parked Fronts (Until Daily Loop Is Live — `2026-12-16+`)

All cards below were moved to low priority (`p=1–15`) and scheduled out to `2026-12-16T00:00:00Z` on `hermes-hub` Aurora (with premature PR-merge wake triggers cleared where applicable) so `worker-a3` and `worker-a4` stay 100% locked onto Section 3:

| Deferred Front | Aurora Cards Parked | Rationale |
|---|---|---|
| **Cogservatory / Observatory polish beyond `PR #287`** | `t_53a94b228b724b09` (`p=30 -> 5`) | `PR #287` is already queued (pos 3); live-stream console wiring is non-blocking for daily voice/screen use. |
| **iOS App Store Phase 1+ & iOS embedded pod cutover beyond `PR #279` Phase 0** | `t_01a211fcd5927efb` (`p=1000 -> 5`), `t_ed5af7b3ae004c08` (`M5.5`, `p=20 -> 2`) | `PR #279` Phase 0 is already queued (pos 4); full iOS signing/App Store & iPhone voice cutover wait until Mac daily loop is proven. |
| **Heavy `ADR-0049` slices beyond `S1`/`S5a`/`S2`/`S3a`** | `t_96c55dba4fad4e73` (`S3b` 3D Metal), `t_97df5797bcec47e7` (`S4a` Chrome MV3), `t_6e15e1311ae34dee` (`S4b` MCPHost), `t_bcbe02dfb5974fb4` (`S5b` `macos.step`), `t_7012ae22e63849b1` (full S1–S5 acceptance) — all `p=2–5` | Prevent `S3b`/`S4a`/`S4b`/`S5b` from bursting into `ready` when `PR #286` merges. |
| **Extra ADRs, rename sweeps, Factory E2E** *(Unforged Stage 2 dropped)* | `t_39ddbde4090a440f` (`p=60 -> 5`), `t_71551739115a42a6` (`p=50 -> 5`), `t_01a2104f2645e713` (`p=2`), `t_01a2084063ee0c84` (`p=2`), `t_01a20d98a8bca347` (`p=2`), `t_c1a10fdc538e4f54` (`p=5`), `t_6be22d54d7bf41b2` (`p=5`); Unforged Stage 2 (`t_01a21c4b5645783f`) & M7 Unforged (`t_01a2218bc911bf01`) retired | Core `ADR-0031` (`PR #235`) is sufficient for peering; self-editing loops and prose sweeps wait for Day 15+; Unforged integration is dropped in favor of direct Coglet-on-CAOS hosted cold-path compute (`docs/plan.md`). |
| **Competing in-process Mac xcframework fork (`M2-A`)** | `t_01a224ab66974e3f` (`p=5`), `t_01a2297376c055a6` (`PR #1093`, `p=5`) | Superseded on the 2-week path by `S5a` bundled `Contents/Helpers/cogletd`. |
| **Premature `M4.x` / `M5.x` / `M6` / `M7` / `M8` cards** | `M4` + `M4.1–M4.5` (`p=3–10`), `M5` + `M5.1–M5.5` (`p=2–10`), `M6`/`M7`/`M8`/shepherd (`p=1`) | Moved out of `games` into `babybear` and parked until `M1c`/`M3` and the Mac vertical slice are live (`M4.1`/`M4.2` HA and `M5.1` tasks sit at `p=10` to lead the next wave). |
| **Hardware-pod & legacy Baby Bear backlog** | EO1 pilot (`t_01a2084b46c24afb`), Go SDK / Echo Dot (`t_01a2084de566df86`), iPhone phone capture steps 0–7 (8 cards), `BB-212` drop-in (4 cards), legacy retention (`p=1000/310/279/248 -> 5–10`), Ring custody (`p=100 -> 10–15`), burn-downs & `bb-sim` (`p=5–10`) | Zero legacy backlog card can preempt the `p=425–500` North-Star queue; only live Mac CPU freeze (`t_01a210318a719031`, `p=250`) and hub-down watchdog (`t_01a2282f64b2ed08`, `p=200`) retain elevated operational priority. |

---

## 5. Aurora Dependency Wiring Fixes Applied (2026-12-01)

1. **Removed dead superseded dependency on `M1a` (`t_01a2218920c7de4c`):** Deleted edge `t_01a2218920c7de4c -> t_b2114c4ea0874a29` and cancelled `t_b2114c4ea0874a29` (which had been superseded by `t_bc6322d834dc4f82` owning `bb#1278` & `bb#1303`).
2. **Cleared misleading `ready`-with-unmet-dependencies holds:** Transitioned `t_01a2218920c7de4c` (`M1a`) and `t_01a2227414d94696` (`M1b.2`) from `ready` (blocked by `admission_hold=unmet_dependencies`) to `blocked (dependency)` so `auto_unblock_dependents` cleanly promotes them on prerequisite completion and the `ready` queue shows only claimable work.
3. **Converged `M2` / `M2-D` onto `S5a` (`cogletd`):** Rewired `t_01a224ad2eb36946` (`M2-D`) and `t_01a2218a5b8e1f6b` (`M2`) off `t_01a224ab66974e3f` (`M2-A` xcframework) and onto `t_8738ca9c1fdc4dce` (`S5a` bundled `Contents/Helpers/cogletd`).
4. **Eliminated `games`-lane starvation:** Moved 20 of 21 product cards out of `games` (which is excluded from `leases.py`'s priority lane ordering) into `coglet` or `babybear` (leaving only Track 1 CI card `t_c4794bfde4824b77` untouched).
