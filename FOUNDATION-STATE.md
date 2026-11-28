# Views/focus foundation: portable acceptance ledger

Owner: t_01a2212a69aa60b2. Branch:
`foundation/softmax-app-views-focus-t_01a2212a69aa60b2`.
This ledger is not qualification of the full PR. Preserve catalog bytes/pin and
nine-operation provisioning. Controls/settings/sensitive action qualification
belongs to t_01a2212b62283fd6 and t_01a2212bcee33604.

## Evidence baseline

Exact native source `b76400f8362bab866e4edd2a9c9890dade90f46d`:
https://github.com/softmax-universe/coglet/actions/runs/46141056977
Completed FAILURE; app/UI and RuntimeHost steps passed. Independently fetched
full log and artifact inventories in the current run, not inferred from source.

| Acceptance item | Status / exact evidence |
| --- | --- |
| Catalog/registry/shared routing/focus/native transport | Implemented, nine-op allowlist introduced 8289f3d; native b764 run passes `test_softmax_app_observe_views_and_focus` (20.749s), including actual closed/absent main and Settings liveness assertions. Full conformance still missing. |
| AX: onboarding/Settings/about/disclosures/palette/pairing/chat/Face/shortcuts | Existing tests passed in b764 run. See `testCoverageLedgerAccountsForEveryAppWindow` and `COVERAGE-GAPS.md`; no blanket full-AX qualification. |
| AX: menu popup | PASS b764: `testCatalogCoverageMenuBarNativeStatusItem` 19.924s; actual status item title and Dialog popup, full descendant comparison. |
| AX: Sign out | PASS b764: `testCatalogCoverageSignOutConfirmationCancelAndReopen` 24.649s; default fixture negative 7.574s. Cancel-only, no identity mutation. |
| AX: independent negative | PASS b764: `testCatalogCoverageDetectsNativeOmittedRegistration` 24.038s; do not recreate it. |
| AX: orb action owner | Implemented after ac38cfc: real AppKit root/custom-action inventory plus full panel XCUI census, strict comparator negatives and native hide/remount/right-click checks. Swift6 Debug/nonDebug parse and actual extracted comparator XCTest pass on Linux; native execution MISSING. No custom-action selector-dispatch proof claimed. |
| AX: passive HUD / Quit Cancel | Implemented after de9eab3: distinct DEBUG presentation selector under validated catalog probe drives talkState/elapsed/level through existing callback (no PTT/machine/capture); five anchored native HUD states + zero-action census + actual appSnapshot CBOR/hide/cancellation; real status-menu Quit NSAlert inventoried and Cancel-only/reopen/liveness. Default-selector negative and pure passive comparator negatives. Native execution MISSING; selector discovery remains unqualified. |
| Same-suite app/mock wire conformance | Source implemented in `apps/softmax-mac/Surface/conformance`: one scenario/runner over actual Rust driver + SDK behavioral mock and native UI wrapper. Actual Linux 10 tests PASS; 18 common steps include reads/events/pagination/focus/retry/schema+epoch refusal/idle health/close. Rust24 PASS; path selector new regression RED->8 PASS; script38 PASS. Required Mac workflow wired; NATIVE EXECUTION MISSING. Bounded review sa-0-46a984ca liveness gap addressed by two advancing idle health frames, null closed focus, hash/step checks and bounded cleanup; follow-up sa-0-0e506783 found no definite blocker in that delta, not full PR approval. |
| Release private-proof exclusion | FAIL b764, diagnosis below; source repair follows b764, native qualification pending. |
| Independent final full-diff review | MISSING. Historical bounded approvals and new source-only Release recommendation are NOT full PR approval. |
| PR integration / exact required CI / merge queue | MISSING. PR180 still OPEN/DRAFT at a9d2df22e08ad09e80f2f20552c117861d55374b on current read. No merge SHA. |

## Release first failure and bounded repair

Artifact `Softmax-release-wire-proof-exclusion` id15263512502 at the exact run:
`audit/release/0016-x86_64.strings.txt` lines1099872-3 contain only these
AppSurfaceWireProof hits: `AppSurfaceWireProof.swift` and its
`Objects-normal/x86_64/AppSurfaceWireProof.o` build path. Corresponding nm
projection has no AppSurfaceWireProof match. The workflow packages the Release
binary AFTER the failing auditor; that binary was not archived. Therefore no
raw section/offset claim is made; the separate Softmax-macOS artifact is Debug,
not a substitute Release image.

Repair: target-local Release `EXCLUDED_SOURCE_FILE_NAMES` excludes the two
entirely DEBUG-guarded proof source inputs (`AppSurfaceWireProof.swift`,
`CatalogSignOutFixture.swift`), preserving inherited exclusions. This removes
conditional-empty compiler inputs/filename metadata rather than permitting
marker bytes. Debug sources, marker list, whole-image/all-slice inspection,
nonempty checks and per-architecture Debug positives remain unchanged.
Source regression first failed on missing configuration, then all22 auditor
regressions and all38 script tests passed. Source configuration is not resolved
Xcode settings or native build proof. Independent separate-session bounded
review sa-0-c0612333 confirmed source safety and the evidence limitation.
Reversal: revert the Release configuration and its regression together; this
restores the diagnosed filename leak, not a passing Release build.

## Active qualification

https://github.com/softmax-universe/coglet/actions/runs/46147413539 completed
FAILURE at `ac38cfc86031f8b24670ecc4ba88c88e12980a07`: app/UI and RuntimeHost
passed; resolved Xcode log confirms the two excluded inputs. Remaining Release
0016-x86_64 strings hits are ONLY `AppSurfaceWireProofCredentials.swift` and its
object build path (lines1099873-4), not the previously excluded filenames.
`de9eab3b822072a839418eb375d67f51ac30e929` adds that third entirely DEBUG input
to the same Release-only exclusion. Regression RED then22 auditor/38script PASS;
separate-session exact-delta review sa-0-8c38a2ee APPROVE, not full PR approval.
All auditor checks/markers/Debug positives unchanged by that repair.

Changed-head run https://github.com/softmax-universe/coglet/actions/runs/46152312637
COMPLETED FAILURE at EXACT de9eab3. RuntimeHost passed; app/UI failed only
`testCatalogCoverageOrbNativeCustomActionOwnerAndRemount`: raw contentView
`accessibilityRole()` was AXUnknown (shown/remount). Release was skipped, NOT
qualified. Archived JSON `2D3CE674-ABDC-4D18-8D07-E828827D2FE6.json` shows the
actual NSButton owner/id/custom action; external XCUI hierarchies
`17E55308-6201-4B69-9BEB-6992C77AC1D6.txt` and
`91F0E89D-D93F-4BD7-8858-1352D67E5F96.txt` both expose Button orb.open_chat
inside Dialog softmax.orb. Bounded repair asserts that effective external AX
role within the same panel, retaining raw role diagnostics, native owner/id/
custom-action multiset and full actionable-descendant census. Production AX is
unchanged; no acceptance of unknown external roles. Independent bounded review
sa-0-3afcd406 found no definite blocker; this is NOT full PR/native approval.
Actual 38 script tests PASS; first wrong-root discovery ran ZERO tests and is
not evidence. Native compilation/execution of this repair remains pending.
Later HUD/Quit source extends forbidden markers and per-arch Debug positives
with `--catalog-presentation-fixture` and `applyCatalogPresentation`.

## Next executable work

1. Qualify the changed Release source repair once; inspect exact first failure,
   never blindly rerun an unchanged required failure. Keep native results bound
   to their tested heads. Do not redo passing menu/signout/negative work.
2. Implement orb/HUD/Quit AX coverage with actual safe snapshots and Cancel-only
   modal path, independent ids/roles/verbs/hierarchy/dynamic-state checks.
3. Implement common wire scenario/runner for app and behavioral mock; coordinate
   minimal shared CI seams per Ground rule7.
4. Integrate scoped foundation into PR180/successor, full independent exact-head
   review, exact required CI, actual queue, verify merge SHA/main ancestry.
