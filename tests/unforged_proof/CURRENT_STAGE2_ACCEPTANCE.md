# Current stage-2 acceptance ledger

**NOT STAGE2 PASS.** This ledger is an operational index, not a new acceptance
contract. Original seven cases, ADR0042 freshness/privacy, independent review,
required CI, native queue, containing-source proof and final evidence review remain.
Historical evidence is never relabeled as current execution.

## Current envelope and entry gate

- Exact containing source inspected: `24f7866163176a54d32d021a528f73c7162eaa43`
  (PR263 merged 2026-11-30T11:56:18Z); fetched main contains it. All seven exact
  merge-group workflows succeeded: 46400372970, 46400372987, 46400373002,
  46400373011, 46400373018, 46400373024, 46400373166. Later push Mac46413846307
  separately cancelled during RuntimeHostTests; its final gate failed. It is NOT
  counted green or substituted for the native-queue producer.
- Fetched Unforged HEAD and origin/main both
  `c8aeece23b674824ed48f3ea39999a11a92f7173`; no new delta observed this run.
- Actual source guard initially REFUSED: three changed entries and one addition.
  Independent delta audit `sa-0-60131442` approves the bounded renewal, subject
  to rebuilding all affected binaries after the inherited dev/test opt-level2
  change. It adds no live-dispatch edge, runtime/wire change or guard weakening.
  Reviewer count prose was wrong: independently measured **242 -> 243** pins,
  three renewed, one added, 239 unchanged. Pin-only commit
  `4ba6688a613f588ab2b086dd080487328ef10f42` passes actual full guard.
  The chosen final containing merge must be checked again before hosted work.
- Actual retained fast suite: 137 normal +137 optimized PASS, no skips. Actual
  selected normal graph:70 packages/native-engine only PASS. These local checks
  do not satisfy any hosted row.
- Portable recovery manifest SHA256
  `b017c833274a9c3dcea59eaceee98f7a7a304860dde4de53489ada73ba75e6d2`,
  tree SHA256 `a05817b649b108a878713342796494d3b36ecab4d60e0192b4604f92665b6478`;
  actual37552-entry manifest/inventory includes repository, private Git and tools.
- All recovered tool bytes were rehashed. **They are PRE-profile-change tools,
  not authorized as the final current build envelope.** Coglet daemon, actual
  sim/native coglet-sandbox-proof, supervisor prepare and static driver rebuilds
  are required under current profile; final paths/hashes/config MUST be captured
  after builds and containing merge. Driver is static-pie. Private Git2.48.1 is
  `98621c5c230181bb238a34127e8840bd0a0a820af19154fc1e0f05175553df26`.
  Recovered Unforge `006b0cf4cc7ec5f6084e42742506bf9bf910df1b24c8736b1ee52da02e02f9de`
  and bridge `9caf04ca9d6c46e644cfc17f40dad9669fc799ef60979b8a685226942659925c`
  use unchanged Unforged source; no binary provenance upgrade inferred.
- No fresh final operator config exists yet. `branch-only-config-a39.json` is
  obsolete PREMERGE input, never authority. Generate new closed schema via
  workspace make_current_config.py only after exact source/guard/tools checks.
- Independently supplied endpoint:
  `e05401185f40e92e694c635fa75ba4a8cdef5bfcb0f7759f0713decfd6c3d6ce`.
  Native worker image:
  `native@sha256:2e92d104eed5ad02c0daa765c4b17aa35f6be942e39248ef53fdd4987b429ff5`.
  Docker A/B immutable pins and old actual resolver are in IMAGE_EVIDENCE.md;
  current resolver/request/config digests must come from the NEW raw batch.
  Credential access exists via auto-tier broker caos.prod.connect; no value belongs
  in this ledger or any artifact.

## Seven named current rows

Every CURRENT hosted row is **NOT RUN on the final containing/build envelope**.
Each future run must bind the above source/Unforged, exact rebuilt tool hashes,
new config digest, independently pinned endpoint/images and actual resolver to
exclusive per-case raw evidence. Missing pins/receipts are failures, not waivers.

| Required case | Historical raw evidence and result | Current gap / required verifier |
|---|---|---|
| hosted_replay_matches_recorded_step_trees | hosted-qualification-interim.tar.xz: original model2+replay9 steps; all full trees and genuine recorded model/adapter outcomes checked; old source/Unforged | NEW qualification.py case; complete per-step objects/status/sidecar/canary verification against new genuine archive |
| hosted_fork_matches_recorded_step_trees | same archive:9 divergent fork steps full-tree PASS | NEW case; exact fork request, genuine diverged recording, every step tree |
| hosted_factory_gate_requires_fresh_execution | same archive: corrected actual sim/native proof acquisition, behavioral PASS9 and rejection3, both raw signed artifacts; first wrong-binary attempt retained | NEW case; fresh challenge/index/operator nonce salts, full native trace+tree closure, executed receipts before signing, second admission/production refusal |
| hosted_changed_image_invalidates_acceptance | hosted-image-interim.tar.xz, actual165a9a1/c8aeece SAME-client A-cold/B-first/B-warm/A-return:2 executions/2remote hits; all4full trees match genuine modelstep1 | NEW case with SAME actual client/program/input/resolver; complete source-bound request/output graphs, sole base delta, exact image/cache/status headers. Docker synthetic/public control is not private isolation |
| hosted_missing_receipt_fails_closed | original batch local copies refuse missing/ambiguous receipt and changed expected image | NEW actual transcript followed by LOCAL missing/ambiguous mutants; do not claim new remote tampering/executions |
| hosted_private_export_requires_grant | original source denial: native_started=false,bridge_started=false,private_staging_writes=0; missing genuine model reply refuses before work | NEW source+full-transport grants and denied-export/missing-reply negatives; keys stay out of bridge/guest/artifacts |
| hosted_replay_has_no_live_effects | hosted-no-effects-interim.tar.xz:47cc741/oldf9c627b source audit+11actual jobs, recorded replies and bounded loopback canaries | NEW rebuilt native-only source closure and case; every full tree, real positive controls and denied contacts; no live provider/adapter dispatcher. No universal syscall-accounting claim |

## Cross-cutting current rows

| Original clause | CURRENT status and next action |
|---|---|
| Cold fresh acceptance, authenticated executed receipts/resolved worker identity | NOT RUN current; require exact request/salt/output/status/sidecar/image bindings for each step. A fresh executed receipt is invocation evidence; nocache+miss inference is not universal bypass acknowledgment |
| Warm controls distinguish hits/execution | Historical RESOLVER_EVIDENCE.md: SAME runner/client2executions/3remotehits. Current warm sequence remains NOT RUN; retain immediate raw receipt/note readbacks and both local memo refs behavior |
| Changed resolver invalidates stale acceptance | Historical resolver A/B tree delta PASS, not worker upgrade. Current sequence NOT RUN; preserve A tree entries, add only validated revision blob, SAME client A cold/warm ->B first/warm ->A return |
| Missing/ambiguous receipts fail closed | New current transcript+LOCAL consistency mutations required; never select only latest note to hide ambiguity |
| Explicit private snapshot/input/reply export/read authority | Existing split source/recipe authorities retained; NEW path must authorize before private decode/serialization and before every transport operation; absent grant unavailable, never automatic upload |
| Recorded model/read outcomes only; no live model/effects | NEW current source/binary graph audit plus genuine traces/negative reply closure and bounded canaries; historical source audit remains labeled historical |
| Rerunnable committed/pushed harness | Existing qualification.py and seven entrypoints committed/landed in prior PRs; renewed pins still need exact-head review/CI/queue. This ledger is committed separately from pin-only change |
| Independent review, CI, queue and containing proof | PR263 done, minimal renewal still needs exact-head review/requiredCI/nativequeue; no source changes may bypass these. Final whole-original-acceptance/raw audit and sanitized <=25MB durable bundles then original kanban_request_review still pending |

## Historical custody and finite next step

Committed historical archives remain byte-preserving evidence with their original
source/tool/image/config pins: see QUALIFICATION_EVIDENCE.md, IMAGE_EVIDENCE.md,
RESOLVER_EVIDENCE.md and NO_EFFECTS_EVIDENCE.md. The older image-unavailable prose
in QUALIFICATION_PLAN/QUALIFICATION_EVIDENCE is superseded by actual existing-image
A/B evidence, not a capacity request. Do not repeat historical completed batches
for a bump alone; only qualify missing final containing-envelope rows. Preserve
partial successes casewise, never call multiple segmented runs one uninterrupted
suite PASS. Stage3 remains gated on actual stage2 PASS.

Next: exact-head review and native-queue landing of this minimal pin renewal,
recheck exact containing source and all tools, commit fresh envelope/config receipt,
then missing seven cases plus current warm/resolver controls, independent raw audit,
durable attachments and original review handoff. No new capacity, paid services,
GPU, device Git conversion, stage3 or runtime effect-path rewrite is authorized.
