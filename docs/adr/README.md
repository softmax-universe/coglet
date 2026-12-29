# Architecture decision records

Status is the current decision state, not evidence of product qualification.
The spec-v0 freeze is accepted under ADR-0009; implementation qualification
and the other ADR status decisions remain separate.

| Number | Title | Status |
|---|---|---|
| 0000 | [Template](0000-template.md) | Template (not a decision) |
| 0001 | [WAMR caps, interruption, wakes and memory](0001-engine-findings-cap.md) | Proposed |
| 0002 | [Common wire conventions](0002-common-conventions.md) | Proposed |
| 0003 | [Determinism rules](0003-determinism-rules.md) | Proposed; R4 amended by freeze proposal; transform qualification pending |
| 0004 | [Hub control and relay protocol](0004-hub-protocol.md) | Proposed |
| 0005 | [Policy, promotion and tickets](0005-policy-promotion-tickets.md) | Policy/promotion accepted under ADR-0019; tickets proposed |
| 0006 | [Core Wasm ABI and atomic step journals](0006-coglet-abi.md) | Proposed |
| 0007 | [Surface transport and portable speech profiles](0007-surface-speech.md) | Proposed |
| 0008 | [WAMR platform findings](0008-engine-findings-platforms.md) | Proposed; renumbered from duplicate 0002 |
| 0009 | [Spec v0 freeze](0009-spec-v0-freeze.md) | Accepted; implementation qualification excluded |
| 0010 | [Heard-audio truncation and speech work handoff](0010-speech-heard-truncation-and-work-handoff.md) | Proposed |
| 0011 | Design-document fold-in | Reserved by orchestrator |
| 0012 | Hub publish-time float rewrite (if ADR-0003 changes) | Reserved by orchestrator |
| 0013 | [Factory database capability and recovery boundary](0013-factory-db-capability.md) | Proposed; PR #41 |
| 0014 | [Isolated M1 echo fixture catalog](0014-m1-echo-fixture-catalog.md) | Accepted; PR #73; implementation qualification separate |
| 0015 | [Executable companion fixtures for archive-profile replay](0015-archive-executable-guest-fixtures.md) | Proposed |
| 0016 | [Release-pinned sandbox world bindings](0016-sandbox-world-bindings.md) | Proposed; PR #78 |
| 0017 | [Recorded game observations and motor-only game extensions](0017-game-observations-and-research.md) | Proposed |
| 0018 | [Local operator control of the reference hub](0018-local-operator-control.md) | Accepted and shipped; implementation qualification separate |
| 0019 | [M3 policy freeze](0019-m3-policy-freeze.md) | Qualified trusted-local Linux integration; release requires exact-head review and merged CI |
| 0020 | [Vocabulary: router, adapter, runtime](0020-vocabulary.md) | Proposed; stage 1 (prose) only |
| 0021 | [Separate surface fixture time from runner watchdogs](0021-conformance-clock-and-watchdog.md) | Proposed; PR #100 |
| 0022 | [Embedded product catalogs and recorded pod command admission](0022-embedded-product-catalogs.md) | Proposed |
| 0023 | [M1 residual qualification disposition](0023-m1-residual-withheld-routes.md) | Proposed; supplements ADR-0009 and ADR-0014 |
| 0024 | [Scheduled speech fixture time independent of runner load](0024-scheduled-speech-fixture-clock.md) | Proposed; extends ADR-0021 |
| 0025 | [Protected local R3 transform publication profile](0025-r3-transform-publication-profile.md) | Proposed; supplements ADR-0003 and ADR-0023 |
| 0026 | [Router push applied boundary](0026-router-push-applied-boundary.md) | Proposed; PR #134; clarifies ADR-0018 |
| 0027 | [Revalidate and resume running coglets after daemon restart](0027-daemon-restart-resume.md) | Proposed; implementation qualification separate |
| 0029 | [Read expiry completion boundary](0029-read-expiry-completion-boundary.md) | Accepted scope decision; shipped (PR #153); implementation qualification separate |
| 0030 | [Softmax app state and semantic controls adapter](0030-softmax-app-surface.md) | Proposed; design only, no implementation qualification |
| 0031 | [Manage port, and patches on a plain filesystem](0031-manage-port-and-filesystem-patches.md) | Accepted decision (#157); shipped (#164, #235); implementation qualification separate |
| 0032 | [Receipt owner nondisclosure](0032-receipt-owner-nondisclosure.md) | Proposed; corrects one frozen fixture expectation |
| 0033 | [Runtime policy attestations and emergency output custody](0033-runtime-policy-producers.md) | Proposed; docs-first producer contract, implementation qualification separate |
| 0034 | [Ready-output retrieval before optional embedded runtime pumping](0034-ready-output-service.md) | Proposed; implementation qualification separate |
| 0035 | [State hash is the git SHA-256 tree id](0035-state-hash-git-tree-id.md) | Accepted & implemented; retained standalone (independent of Unforged) |
| 0036 | [A cogent has no centre; it is present on a few coglets](0036-distributed-cogent-and-presence.md) | Proposed; wire and partial implementation exist; inventory and remaining gaps in the ADR |
| 0037 | [Baby Bear iOS command disposition for the embedded cutover](0037-babybear-ios-command-disposition.md) | Proposed; status admission only, physical qualification separate |
| 0038 | [Private observation ownership and transfer fences](0038-private-observation-ownership.md) | Accepted decision (#204); implementation qualification separate |
| 0039 | [Fail-closed iOS process-scoped runtime clock](0039-ios-process-runtime-clock.md) | Accepted and shipped (#207); renumbered from duplicate 0038; physical qualification separate |
| 0040 | [Coglets live in unforged repos; hubs and smart routers](0040-hubs-and-coglets-on-unforged.md) | Amended (2026-12-01): Unforged repo/user storage dropped (`docs/plan.md`); hub (router + optimizer), coglet kinds, and presence retained |
| 0041 | [Database functional qualification and bounded runner I/O](0041-database-functional-watchdog.md) | Proposed; extends ADR-0021 for the database engine-seam adapter |
| 0042 | [Router storage on Unforged, without replacing runtime boundaries](0042-router-on-unforged.md) | Withdrawn (2026-12-01): Unforged dropped for Coglet; router stays on `coglet-hub` and hosted cold-path targets CAOS directly (`docs/plan.md`) |
| 0043 | [Reserved local emergency admission](0043-reserved-emergency-admission.md) | Proposed; implementation qualification separate |
| 0044 | [M2b real-Mac acoustic proof: measured distributions and thresholds](0044-m2b-acoustic-proof-thresholds.md) | Accepted for the Mac mini tone/scripted-ASR rig; laptop AEC, real voice, hot-unplug untested |
| 0045 | [Presence and attention router wire](0045-presence-attention-router-wire.md) | Proposed; refines ADR-0036; implemented Store/wire and remaining runtime gaps listed |
| 0046 | [Router peering and authority intersection](0046-router-peering-and-authority-intersection.md) | Proposed; resolves ADR-0040's peering deferral |
| 0047 | [Bounded local operator manage observations](0047-local-operator-manage-observations.md) | Accepted and shipped (PR #235); implementation qualification separate |
| 0048 | [Scoped memory at the trusted local disclosure boundary](0048-scoped-memory-query-boundary.md) | Proposed; supplements ADR-0038 |
| 0049 | [Softmax Mac companion adapters and helper-process isolation](0049-softmax-mac-companion-adapters.md) | Proposed; design and capability contracts, staged vertical-slice implementation separate |
| 0050 | [Grant-gated `hub.realtime_token` router method](0050-hub-realtime-token.md) | Accepted (PR #290) |
| 0051 | [Authorized Face work handoff and honest asynchronous reports](0051-face-authorized-work-handoff.md) | Proposed; ADR only, no installed executor or grants |
| 0052 | [Opt-in WorkRouter intent catalog registration](0052-extensible-work-intent-catalogs.md) | Accepted and shipped; exact per-link configuration, no implicit grants |
| 0053 | [Original Work administrative retirement](0053-work-retired-unknown.md) | Proposed; no production recovery until complete reviewed implementation |
| 0054 | [Dynamic coglet provisioning (`hub.provision`, Router 2.3)](0054-dynamic-coglet-provisioning.md) | Proposed; opt-in live hub+runtime provisioning behind operator ceilings |
| 0055 | [Built-in `llm.chat` gateway capability](0055-llm-chat-gateway.md) | Proposed; multi-turn history, tools, caching, thinking, and `/data/` media refs |
| 0056 | [Pair the browser extension automatically](0056-automatic-browser-pairing.md) | Proposed; amends ADR-0049's opt-in for Native Messaging only |
| 0057 | [Chrome tools for the paired router](0057-chrome-tools-for-the-paired-router.md) | Accepted; the paired local router asks, the Mac app's browser bridge enforces the site list and Stop |
| 0058 | [Where Babybear conversation send and reply run](0058-babybear-conversation-placement.md) | Accepted for placement only (installed Work host); reply text open; not implemented |
| 0059 | [Typed grounding-answer path from the user's surface to the App Coglet](0059-grounding-answer-path.md) | Accepted (option A); catalog and reference round-trip test only, no surface control or return route |
| 0060 | [Use every site the person allows in Chrome](0060-every-site-chrome-allows.md) | Accepted; replaces the default site list of ADR-0056 and ADR-0057 with Chrome's own permission and a blocked list |
| 0061 | [Work in Chrome tabs that are already open](0061-chrome-tabs-that-are-already-open.md) | Accepted; amends ADR-0057 so a request can use the person's open tab or go on in an earlier one |
| 0062 | [Page queries and code for Chrome tasks](0062-page-queries-and-code-for-chrome-tasks.md) | Accepted; amends ADR-0049 and ADR-0057 with XPath over a redacted copy of the page and a sandboxed script that calls the Chrome tools |
| 0063 | [Tell the router what the person is looking at](0063-screen-facts-with-each-request.md) | Accepted; amends ADR-0057 and ADR-0061 so each request carries facts about the app, page, selection, mouse and clicks |
| 0064 | [Edit any page in Chrome](0064-edit-any-page-in-chrome.md) | Accepted; amends ADR-0049 and ADR-0057 with edits to what a page shows, as checked CSS and HTML, with undo |
| 0065 | [Find and tidy the person's own tabs](0065-tidy-the-persons-tabs.md) | Accepted; amends ADR-0061 so a request can list, show, close, group and move the tabs the person has open |
| 0066 | [Keep page edits for the next visit](0066-keep-page-edits.md) | Accepted; amends ADR-0064 so an edit can come back when the page or site is opened again, with a list to switch off and remove |
| 0067 | [Videos, pictures, saved text and watched pages in Chrome tasks](0067-videos-pictures-and-saved-text-in-chrome.md) | Accepted; amends ADR-0057 with video controls, one picture of a page, new text files in Downloads and pages that Chrome looks at again |
| 0068 | [Harmless steps in Chrome need no approval](0068-harmless-steps-need-no-approval.md) | Accepted; amends ADR-0049 and ADR-0057 so choosing, opening, filtering and searching need no card, and dialogs without secrets can be used |
| 0069 | [Coglets do whole tasks in Chrome](0069-coglets-do-chrome-tasks.md) | Accepted; amends ADR-0057 so that coglets do Chrome tasks and may press a button that sends, buys or deletes after a card for each press |
| 0070 | [Recover the Mac app runtime after a reboot](0070-mac-runtime-reboot-recovery.md) | Accepted; amends ADR-0039 for the Mac app helper; real-Mac reboot qualification separate |
| 0072 | [One active face in each place](0072-one-active-face-per-place.md) | Accepted; builds on ADR-0036 so the app's bear goes before the Chrome extension's, and that before a web page's own, and all of them speak for the person's own cogent |
| 0073 | [Scripts for working buttons and widgets, approved one by one](0073-approved-page-scripts.md) | Accepted; amends ADR-0049, ADR-0057 and ADR-0064 so that Softmax may run a script on a page after the person has seen its code and said yes |
| 0074 | [The adoption page keeps its own bear](0074-the-adoption-page-keeps-its-bear.md) | Rejected (2026-12-23); ADR-0072 holds on cogent.softmax.com too |
| 0075 | [Files for a page, chosen on the extension's card](0075-files-chosen-on-the-extensions-card.md) | Accepted; amends ADR-0049, ADR-0057 and ADR-0069 so that Softmax may ask for a file, which the person picks and approves in one step |
| 0076 | [Harmless dialogs on six European languages](0076-harmless-dialogs-six-languages.md) | Accepted; amends ADR-0068 so harmless dialogs on German, French, Spanish, Portuguese, Italian and Dutch pages can be read and filled in without approval while clicks still require commit |
| 0077 | [Detached mission admission receipt on `speech.work_result`](0077-detached-mission-admission-receipt.md) | Accepted; amends ADR-0051 so durably admitted detached work completes `speech.work_result` once with `{accepted: true, request}` and moves to `s.detached` |
| 0078 | [Opt-in single-window live visual stream for visual proactivity](0078-live-window-visual-stream.md) | Proposed; amends ADR-0049 for opt-in single-window `SCStream` → `GeminiLiveTransport.sendScreenFrame` with per-frame privacy/revocation gates |
| 0079 | [A web page with a runtime is part of the cogent's presence](0079-web-pages-in-presence.md) | Accepted for live-listener-only reporting, with no saved visit history; builds on ADR-0036 and ADR-0072 |
| 0080 | [One display record for applications, games and pages](0080-one-place-display-record.md) | Proposed; adds conversation v9 `place_presence` beside the v3-v8 frames of ADR-0079 |
<<<<<<< a513671b41866057b191a5fbb8dcaaa331762a8e
| 0081 | [One picture of the tab after a page edit](0081-a-picture-after-a-page-edit.md) | Proposed; amends the private-frame rule of ADR-0049 so the router's model may see an edited tab, including password, payment and sensitive pages |
=======
| 0082 | [Explicit native extension switch](0082-native-extension-switch.md) | Proposed; narrowly amends ADR-0049 off-state admission for status and person-click enable, with opt-in fixed disabled reasons |
>>>>>>> 807839282206ca75f4e2485a7f2158cdbedb8db0

0002 belongs to common conventions; the platform findings retain their evidence
unchanged under 0008. After `spec-v0`, changes to frozen contracts require an ADR,
matching schemas/fixtures/cases and regenerated consumers. Policy, promotion and
tickets freeze separately at M3.
