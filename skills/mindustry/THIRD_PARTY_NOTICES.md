# Third-party notices and provenance

This directory is a new JavaScript implementation of strategy ideas and contract
semantics. No Mindustry engine, sprites, jar, upstream planner source, or viewer
source is bundled. Native dependencies remain in their owning repositories.

## mindister contract reference (read-only)

Repository: https://github.com/softmax-universe/mindister

Inspected `origin/main` at `4dccbd330ec20e568e03af9f0fe1165cd60727d0`:

* `schemas/world-state/schema.json` and `coworld_adapter.py`: summary/slice
  `stateVersion`, native building/unit/queue rows, full versus lite observations,
  run-length terrain, unknown derived metrics and inventory ID semantics.
* `schemas/action-intents/schema.json`, `coworld_mapping.json`, `README.md`:
  six intent types, native carrier names and limits, accepted/admitted versus
  completed results, native rejection diagnostics and open-panel gap.

No root LICENSE was present in that checkout. This pack references the public
contract shapes and semantics; it does not copy mindister implementation code
or assert a license grant for that repository.

## coworld-mindustry strategy and native API reference (read-only)

Repository: https://github.com/softmax-universe/coworld-mindustry

Inspected `origin/main` at `ce98e9d8920e317a0c219e1b4e9cc689b29f4cf2`:

* `coworld/mindustry/guide.md`: native orientation, budgets, ownership/range,
  building completion, player respawn, configuration and command vocabulary.
* `coworld/mindustry/players/planner/extractions.bas`, `basedefenses.bas`,
  `baserepairs.bas`, `ammunition.bas`, `antiair.bas`, `armies.bas`,
  `progressions.bas`: nearest extraction, footprint-aware routing, defense
  approaches, ammunition, repair coverage and phased progression ideas.
* `coworld/mindustry/viewer/layouts.mjs`, `antiair.mjs`: native even/odd anchor
  footprint conventions, conservative terrain/ruin handling and turret sizing.
* `examples/mindustry/java/mindustry/softmax/Evaluation.java`: concrete command
  row format, native content catalog namespaces, configuration tags and
  command-specific admission status precedence. Reference only, not copied.

The coworld repository root license notice is preserved below:

MIT License

Copyright (c) 2026 Softmax

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

Asset exception: The generated water textures and previews now stored under
polyworld_art/terrain/cartoon_water/ retain their CC0 1.0 Universal dedication.
The full CC0 terms are included in the polyworld_art repository's root
LICENSE and at https://creativecommons.org/publicdomain/zero/1.0/legalcode.en.
Third-party content retains its separate license notices.

## Mindustry engine and assets (not distributed here)

Mindustry is a separate upstream project by Anuken and contributors:
https://github.com/Anuken/Mindustry

Coworld carries `coworld/mindustry/LICENSE-Mindustry.txt`, GNU General Public
License version 3, and separately identifies upstream engine/assets in its guide.
Those dependencies retain their own notices and distribution obligations. This
source-only strategy pack does not relicense them, bundle engine code/assets,
or settle native linkage/distribution questions. Consult the native distribution
and its full license before distributing any engine or asset bundle.
