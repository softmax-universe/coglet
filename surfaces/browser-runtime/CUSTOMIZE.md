# Customize

The public page has Talk and Customize tabs. Save uses the session-authenticated
GET/PUT `/v1/connect/appearance`; Undo restores the saved draft. Failed saves
keep the draft. Outfits and unknown fields/names survive changes to other fields.
No avatar packs, scripts, uploads, runtime, talk key, microphone or speech are
added by the preview. The corner face's presence arbitration is unchanged.

## Shared catalog and API mapping

`web/js/babybear/catalog.js` is the single registry of ten bears and eight
schemes. API `avatar` is the decimal catalog ID as a string (`"1"` through
`"10"`). The existing `"classic"` is an alias for ID 1 (Biscuit), retained until
the person explicitly picks a bear. API `colors` is the scheme's `name`:
`original`, `tuxedo`, `panda`, `cocoa`, `blossom`, `mint`, `midnight`, `sunshine`.
`original` means that bear's own palette. Bear and colors are independent.
Unknown names render with the default but are never written back as defaults;
changing colors alone preserves an unknown avatar and outfit. Saving nothing
is disabled. An account choice overrides `babybear-appearance-v1` local storage;
the origin picker is hidden after the account choice loads and cannot replace it.
A failed GET leaves the origin fallback alone and Customize cannot save it.

## Renderer seam

`babybear/stage.js` exports `Stage(canvas)` with `select({bear, scheme})`,
`show(behaviorName)` and `draw(clockSeconds, still)`. Customize also accepts a
stage instance for replacement renderers. This is drawing only, not another
active face under ADR-0072/0074. The visible preview moves even when another
face is active; document/tab hiding cancels drawing. Reduce Motion samples
still poses. Resting, thinking and speaking loop; other behavior buttons play
once and return to resting. Tiles are drawn once on load/color change, not in
the animation loop. A WebGL2 stage can replace this implementation independently.

World ignores zero-size reflows while Talk is hidden. ResizeObserver reflows
against actual geometry when Talk is visible again, retaining saved placements.
The Adopt me tag is hidden in Customize.

## Verification and delivery

`dev/customize.test.mjs` runs Chromium on real markup, World, corner bear and
stage with a fixture session API/Worker, at 1280 and 390 px. Pass a screenshot
directory as its argument. It covers all 80 bear/scheme combinations, pixels,
Save/failure/Undo/reload, keyboard, motion and placement retention. This does
not replace integration with the real appearance service or live acceptance.

After merge, the page operator must build this browser-runtime revision
(`build.sh`, including generated pages and expressions) and serve its
`build/web` through the page service's `--runtime-web-dir`. If that service
pins Coglet, raise its pin to a revision containing this change before building.
The appearance API must already be available. No deployment is performed here.
Reverting the UI does not delete saved appearance values; old clients can
still read the string fields and ignore unsupported IDs.
