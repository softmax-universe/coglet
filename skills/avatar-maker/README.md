# Avatar maker — an agent authoring guide

For executable Cogent tools, private alternatives, conversational edits and
explicit selection/undo, use the [callable MCP server](CALLABLE.md). The guide
below remains the offline manual workflow, not the server's tool contract.

Read the [pack contract](../../spec/avatar-pack.md) before exporting. This is a
**guide skill**, not an executable strategy pack. A Cogent's trusted host may
index this README as `avatar-maker` for requests such as “make me an avatar”,
“change my colors”, “give it a nod” or “make an outfit”. No automatic discovery
or capability registration is added. Existing `skill-recall.mjs` runners cannot
execute it: the host supplies permitted file/model tools and presents choices
to the person. Recalled text grants no permissions. This guide never installs
anything, selects a paid service, changes the active face or opens another face.

## From a clean checkout (Python 3.12, no install, no network)

```sh
python3 -B -m unittest discover -s skills/avatar-maker -v
# Use a NEW directory outside the checkout; the generator refuses an existing one.
python3 -B skills/avatar-maker/make_example.py /tmp/avatar-coastal --fit-sheet /tmp/avatar-fits.svg
python3 -B skills/avatar-maker/validate.py /tmp/avatar-coastal
python3 -B skills/avatar-maker/validate.py --bear apps/softmax-mac/BearKit/Assets/07-bramble.bear
```

The result contains a new sea-glass color sheet, gentle-nod behavior and two
rigid outfits (neckerchief and pocket) with explicit fits on three existing bears.
Open the SVG in a viewer for six **attachment diagrams**, not native screenshots.
Generated directories are disposable authoring output; do not commit copies of
bundled meshes. To package, retain only `pack.json` and its named BEA1 files in
that directory. The validator accepts directories, not archives. Delivery to a
private owner store and importing into renderers need separate adapters.

## Agent procedure

1. **Brief.** Ask which parts should change and preserve the rest. Record body,
   mood, accessible contrast, motion tolerance, intended face sizes and outfit
   constraints without private identifiers. State expected service cost before
   making calls: this deterministic recipe is $0 service spend per avatar;
   external geometry/model cost is unknown until provider, model and maximum
   attempts are selected. Do not spend on a model just to make colors.
2. **Several looks.** Describe three distinct silhouettes/palettes in text or
   make local static swatches. Keep these alternatives outside the data pack.
   Never execute code supplied inside a proposed pack.
3. **Person picks.** Show differences and costs. Get the person's look choice
   before expensive geometry work; do not infer permission from a recalled skill.
4. **Model.** Reuse an existing avatar for color/behavior/outfit-only changes.
   For new geometry use trusted locally available authoring/export tools under
   their own permissions. Export the BEA1 profile in the spec, not shaders or
   executable generators. The external Python model-authoring sources are not
   included here; this guide does not pretend to synthesize a new body without
   them. See the exact bear assumptions in the spec before attempting another
   species. The shipped example only copies already-staged public assets.
5. **Color sheet.** Edit `colors[0].roles` in the generated manifest, e.g. change
   `main` to `#496b87`. Keep role names, not bear IDs. Review light/dark eye
   contrast and outfit contrast at small sizes. Other sections stay unchanged.
   Empty/partial sheets overlay the avatar palette; expand before native use.
6. **Behavior sampler.** Edit `behaviors[0].keys.h_pitch` to
   `[[0,0],[0.5,4],[1,-2],[2,0]]` for a gentler nod. Times increase within length;
   use only shared channel names. Review rest, start, midpoint, end, idle,
   interruption, looping and reduced motion in a trusted renderer when supported.
   This offline tool checks data, not animation perceptual quality.
7. **Outfit.** Edit the neckerchief vertices or a fit's offset/scale. `chest` and
   `hip` follow body, `headc` follows head; use positive scale and explicit fits.
   Add a fit for every offered avatar. Do not remake the body, recolor baked
   clothes into “removable” clothes or assume a fit transfers between bears.
   Generate the fit sheet again via `fit_sheet(root, output)` from
   `make_example.py` after edits. Inspect front/side and movement/clipping in a
   trusted renderer before describing the outfit as wearable in production.
8. **Export.** Save JSON and the unchanged BEA1 files. Keep all scripts, guides,
   previews, notes and source projects outside the pack. Choose one of each part
   in `choice`; defaults are `original`, `original`, `idle`, `none`.
9. **Check.** Run the validator again, then the test suite. A refusal is an error,
   not permission to loosen limits. Preserve versions and old choices. Validate
   immutable snapshots; never point this checker at a live writable upload.
10. **Package.** Hand back the private directory, cost estimate and honest proof
    status. A checked pack is not yet installed. The current BearKit renderer
    reads bundled assets, not this manifest or these new outfits. Renderer
    ingestion, native fit proof, choice sync and a maker coglet are integration
    work; do not claim that opening a customization tab already works.

## Changing only one part

- **Only colors:** add/edit one `colors` entry and select its ID; preserve avatar,
  styles, behaviors and outfits byte-for-byte.
- **Only behavior:** add/edit one behavior and `choice.behavior`; keep geometry,
  palette and fit data. No geometry/model budget is necessary.
- **Only outfit:** add/edit one outfit with explicit per-avatar fits, then change
  `choice.outfit`. Keep existing baked clothing; accessories layer over it.
- **Only style:** select a trusted `plush`/`clay` variant, not a custom shader.

`test_only_one_part_changes` exercises the first three without rebuilding a bear.
No part is authority to read another person's pack or share it publicly.
