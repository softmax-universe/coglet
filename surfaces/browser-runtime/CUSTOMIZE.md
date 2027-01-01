# Customize

The public page has Talk and Customize tabs. Save uses the session-authenticated
GET/PUT `/v1/connect/appearance`; Undo restores the saved draft. Failed saves
keep the draft. Outfits and unknown names survive changes to other fields.
No avatar packs, scripts, uploads, runtime, talk key, microphone or speech are
added by the preview. The corner face's presence arbitration is unchanged.

## Shared catalog and API mapping

`web/js/babybear/catalog.js` is the single registry of ten bears and eight
schemes. The mapping (`web/js/babybear/looks.js`):

| API `avatar` | catalog ID |
| --- | --- |
| `biscuit` (and the existing `classic`) | 1 |
| `mochi`, `purl`, `pebble`, `pop` | 2, 3, 4, 5 |
| `nimbus`, `bramble`, `cocoa`, `fig`, `luna` | 6, 7, 8, 9, 10 |

API `colors` is the scheme's `name`: `original`, `tuxedo`, `panda`, `cocoa`,
`blossom`, `mint`, `midnight`, `sunshine`. `original` means that bear's own
palette. Bear and colors are independent. Unknown names draw as the default but
are never written back as defaults; changing colors alone keeps an unknown
avatar and the outfit.

A saved choice overrides `babybear-appearance-v1` local storage and hides the
origin picker, including the existing `classic`/`original` defaults. A failed
GET changes nothing. The stored value is kept until an explicit selection.

## Changes from other surfaces

Open pages follow a saved change without a reload (`follow` in `looks.js`): a
`BroadcastChannel` named `cogent-appearance-v1` between tabs of one browser,
`{"type":"appearance", …}` frames that Cogora sends a connected runtime
(`watchAppearance` in `coglet-runtime.js`), and a GET each time the runtime
connects. A face keeps the highest `revision` it has seen and ignores older
ones. A loaded, unchanged draft follows; a changed one stays, and its next Save
is refused with 409.

## Renderer seam

`babybear/stage.js` exports `Stage(canvas)` with `select({bear, scheme})`,
`show(behaviorName)` and `draw(clockSeconds, still)`. Customize also accepts a
stage instance for replacement renderers. This is drawing only, not another
active face under ADR-0072/0074. The visible preview moves even when another
face is active; document/tab hiding cancels drawing. Reduce Motion samples
still poses. Resting, thinking and speaking loop; other behavior buttons play
once and return to resting. Tiles are drawn once on load/color change, not in
the animation loop. The tiles are portraits, never ten animation loops.

World ignores zero-size reflows while Talk is hidden. ResizeObserver reflows
against actual geometry when Talk is visible again, retaining saved placements.
In Customize the Adopt me tag and the corner bear's bubble and field are
hidden; a click on the corner bear goes back to Talk.

## Verification and delivery

`dev/customize.test.mjs` runs Chromium on real markup, World, corner bear and
stage with a fixture session API/Worker, at 1280 and 390 px. Pass a screenshot
directory as its argument. It covers all 80 bear/scheme combinations, pixels,
Save/failure/Undo/reload, keyboard, motion and placement retention. This does
not replace integration with the real appearance service or live acceptance.

The preview is `babybear/bear-stage.js`: the WebGL2 bears, with `Stage` as its
fallback. Only the chosen bear loads, once Customize is drawn. The tiles start
compact and become 3D still pictures, which fetches all ten models (about 15 MB
uncompressed). The corner bear is still compact. Frame rates on a real GPU and a
comparison with the Metal renderer have not been made.

After this merges, the page operator must build that browser-runtime revision
(`build.sh`, including generated pages and expressions) and serve its
`build/web` through the page service's `--runtime-web-dir`. If that service
pins Coglet, raise its pin to a revision containing this change before building.
The appearance API must already be available. No deployment is performed here.
Reverting the UI does not delete saved appearance values; old clients can
still read the string fields and ignore unsupported IDs.
