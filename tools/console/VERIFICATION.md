# Verification notes

## Acceptance run

Executed in an isolated pool checkout, after restoring the original read-only source export. Input ZIP
SHA256: `68da204ddd1c2e8f43e1143df7d0d22a291a7002f02eecda1865df2d6f69aecd`.
Original `app.js` and `tests/component_drag.py` matched the owner-provided hashes before refinement.
No hub source, preview process, user data, `tools/visualizer`, or runtime protocol files were changed.

- `python3 tools/console/tests/test_console.py`: **10 tests, OK**.
- `uv run --with playwright python tools/console/tests/browser_smoke.py`:
  **ALL BROWSER ACCEPTANCE CHECKS PASSED**.
- `uv run --with playwright python tools/console/tests/component_drag.py`:
  **ALL COMPONENT DRAG CHECKS PASSED**.
- Browser: installed Playwright Chromium (system Chrome is not installed on this worker).
  Tests use real pointer events, DOM assertions, JSON downloads and imports; no mocked HTTP responses.
- Desktop (1600 × 1150) and narrow (640 × 960) PNGs are regenerated in `screenshots/` by smoke.

- `node --test tools/console/tests/*.test.mjs` (repo root) or `node --test` (from `tools/console`): DOM-free unit tests for
  `live_logic.js` — live event de-dup and 1800 ms activity decay driving edge flow `active`|`idle`, the
  2048-entry `seenEvents` cap (oldest evicted first), tail hex→bytes decoding with the 2048-character log
  window, and presence-state→badge-label mapping. `app.js` imports these pieces; behavior is unchanged.

### Added acceptance

The smoke test asserts mutually exclusive SVG structures for all three kinds: runtime hosting frame and
slots, executable Coglet body and pins, surface panel with inset preview and two I/O ports. It exercises
selection and separate-region drilldown/close for each, without removing the original regions.

The self-contained component-drag test opens duplicate physical views and a logical assembly reference,
then moves the same Coglet through a real pointer gesture. All three instances and both static/animated
incident edges must follow; it checks zoom-scaled numerical deltas, upper/lower bounds, Escape,
pointercancel and capture-loss rollback, export/import positions, subsequent click selection and
Reload resetting to unchanged source. A drag does not open the inspector. Servers use ephemeral ports
and `finally` cleanup; no shared preview or fixed port is required.

The original standalone drag script depended on a pre-existing port 8766 server and system Chrome.
It now retains that script's acceptance while owning its own server/data/browser and discovering a
system or installed browser. Focused tests do not claim real-device/runtime integration coverage.
Repository required CI and independent exact-head review are tracked on the published PR.
Tests close their browser, stop/server-close their HTTP server and join their producer thread in `finally`.
The actual CLI startup path is separately exercised in a subprocess which is terminated and waited for.

## Defects found and corrected during acceptance

### Compact document export

Independent review reproduced a valid 445,258-byte compact import whose pretty serialization exceeded
the 1,000,000-byte cap. Export previously threw an uncaught exception and produced no download.
Export now falls back to compact JSON and reports visible errors for genuinely oversized layouts.
The browser regression round-trips the original case, exports a document exactly at the byte cap,
opens another region to exceed it, checks the visible error, then closes the region and exports again.
Follow-up independent review found server reserialization similarly inflated valid source bytes. The
server now returns the original bytes only after validation. Browser coverage exercises the exact-cap
file through startup and Reload; a Python regression checks near-cap compact Unicode bytes unchanged.

The following historical source-input defects and their regression coverage are retained:

### Canvas scroll ownership

**Problem:** after nested view navigation, Find and source reload, dragging the World title failed. A real
browser probe measured that title at x=-619.30, outside the viewport; its expected design position was still
x=35. A follow-up assertion of `viewport.scrollLeft/scrollTop == [0,0]` failed before the correction.

**Why 1:** screen-space hit testing no longer matched plane coordinates — evidence: the title bounding box
and `elementFromPoint` returned no object at the planned drag point.
**Why 2:** the browser had scrolled the viewport while focusing/scrolling nested SVG elements — evidence:
the explicit viewport-scroll assertion failed after the interaction sequence, even after reloading layout.
**Why 3 / Root (happened):** `overflow:hidden` clips paint but remains a browser-scrollable container.
The app owned pan/zoom through transforms but had inadvertently left a second coordinate owner active.
**Root (not caught):** the first screenshot was correct because it preceded nested focus/navigation. A
static screenshot alone did not exercise the scroll precondition. The sequential browser smoke caught it
before delivery, then retained a zero-scroll regression assertion.
**Recurrence:** first occurrence in this new Console; changing only the test drag target/reloading did not
resolve it (same failure survived). The final correction removes the competing scroll mechanism.

Countermeasure: viewport uses `overflow:clip`, so programmatic/focus scrolling cannot change the coordinate
origin. Proof: the unchanged sequential pan/navigation/reload/drag test and zero-scroll assertion fail
before this change and pass afterward. Pointer pan, zoom buttons/wheel, Fit and exported coordinates all
pass on the same run. Double-click opening also hides the click inspector so it does not cover the newly
opened interior; concurrent child close is verified through real pointer clicks, not forced clicks.

### Malformed reference values

**Problem:** an array-valued `root` caused Python `TypeError` instead of a validation `ValueError`.
**Why 1:** a non-string reference reached dictionary membership — evidence: initial failing
`test_malformed_reference_types_are_validation_errors` traceback at `root in index`.
**Why 2 / Root (happened):** reference existence checks initially assumed scalar types instead of checking
reference types before lookup. **Root (not caught):** valid fixtures and missing-string-reference cases
cannot exercise unhashable JSON values; the added malformed-type case did and failed before correction.
**Recurrence:** first occurrence in the new validator.
Countermeasure: type-check reference fields and optional rendered fields before use; retain malformed
root/attention/edge/region/kind/preview/description cases and missing-attention coverage. Proof: that named
Python acceptance test now passes, together with browser invalid-reference/type/cycle checks and import
error recovery. No acceptance criterion was dropped.

### Oversized integer validation

**Problem:** a coordinate containing a 2001-digit integer raised `OverflowError` in Python's `math.isfinite`
instead of a validation error. **Why 1:** finite checking converted an unbounded Python integer to float —
evidence: failing `test_finite_bounded_coordinates_text_size_version_and_depth` traceback. **Why 2 / Root
(happened):** the magnitude guard ran after that conversion. **Root (not caught):** NaN, infinity, and values
just beyond the coordinate limit did not cover arbitrarily large valid JSON integers. **Recurrence:** first
occurrence in this new validator. Countermeasure: compare magnitude before conversion, short-circuiting
oversized integers. Proof: the newly added `10**2000` case failed before that one-line change and passes in
the final complete Python run. The full browser suite also passes on the same final source hashes.

## Remaining limits

See README's deliberate limits: fixed-size regions, JSON topology editing, static synthetic observations,
one presence snapshot, no autosave, and no runtime integration. These are explicit boundaries, not stub
implementations claiming runtime functionality. At 640 wide, Fit provides an overview; zoom/pan and search
provide details. No source file is overwritten by the browser or HTTP service.
