# Minecraft skill pack third-party notices

Adapted from softmax-universe/coworld-minecraft at 5effc0c6668f554775ab3b50255d4ef414305e9a: game-pack/skills/_toolbox.js, build-shelter.js, gather-wood.js, go-to.js, follow-friend.js, unstick.js, scout-stash.js; bot/sdk/controller.js and bot/skills/skill-recall.js. Changed to standard ESM imports, namespaced CraftMax resources, bounded integer actions, evidence-based completion, explicit storage coordinates and registration-bound AIDE 2 execution. No Mineflayer code or dependencies are included.

Wave 2 additionally adapts craft-tools.js, mine-stone.js, mine-iron.js, mine-down-safely.js, delve.js, tech-tree.js, prepare-for-night.js, eat-when-hungry.js, get-food.js, fight-hostile.js, flee-and-return.js and guard-friend.js plus seal_lava.js from that same source revision. Shared recipe, food, staged progression, retreat and liquid-cover ideas are rewritten over the registration-gated terminal-act boundary. The optional survival profile is a locally documented offline simulation, not an upstream CraftMax schema snapshot. No injected game-data chunks, generated source concatenation or Mineflayer implementation is bundled.

The provenance and MIT license texts below are retained from the upstream notices. References to bot files describe upstream provenance, not additional files bundled here.

## Mindcraft (ported)

Source: https://github.com/mindcraft-bots/mindcraft @ e1c1fc3ffa481506c2445fc639e16dba504b5920
Files ported into `bot/skills/`: `src/agent/library/skills.js` -> `skills.js`, `src/agent/library/world.js` -> `world.js`, helpers from `src/utils/mcdata.js` -> `mcdata.js`.
Also taken: the one-line `mineflayer-pvp` patch (`physicTick` -> `physicsTick`, `patches/mineflayer-pvp+1.3.2.patch`).
Changes (owner rules, WP1): the cheat, `/tp` and `/setblock` paths are deleted; combat targets hostile mobs only (never players, pets, villagers, golems); containers use normal player access; breaking other players' protected blocks is refused;
the block search is no-x-ray (only blocks the body can perceive); pathfinder movements go through our rails; villager trading is not ported; `!searchWiki` and the multi-bot chat code are not ported.

MIT License

Copyright (c) 2024 Kolby Nottingham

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

## Mindcraft, second batch (ported)

Same source and commit as above (https://github.com/kolbytn/mindcraft @ e1c1fc3ffa481506c2445fc639e16dba504b5920, MIT, Copyright (c) 2024 Kolby Nottingham; licence text above). Ported into `bot/skills/oss-acts.js` (header names the origin): `placeBlock` with a preferred face -> `place_on`, `goToBed` -> `bed`, `showVillagerTrades`/`tradeWithVillager` -> `trade`, `shouldPlaceTorch`/autoLight -> `torch`.
Changes: villagers and wandering traders only, never attacked; building and placing acts check the whole site against the rails (`insideOrUnderBuild`, `nearOthers`, protected blocks) before the first block; failures carry machine codes.

## Voyager (ideas and call sequences ported)

Source: https://github.com/MineDojo/Voyager @ 55e45a880755d0c8c66ca7fb5fe7962ac8974f89 (`voyager/control_primitives/`, `skill_library/`).
Adapted into `bot/skills/oss-acts.js` (`explore` from exploreUntil, `shoot` from shoot, `reclaim` from givePlacedItemBack, `fish` from catchThreeFish) and into the strategy skills in `game-pack/skills/` (`tech_tree`: the mineWoodLog ... craftIronPickaxe chain; `make_food`: the cook/fish/plant skills; `scout_stash`: useChest and exploreUntil). Rewritten for this body's act schema, receipts and rails; no Voyager code is run, and no LLM, prompt or mineflayer-hawkeye code is taken.
Changes: hostile-only shooting, normal container access, reclaiming own placements only, perceivable targets only (no x-ray). Full inventory and mapping: `docs/OSS-SKILLS.md`.

MIT License

Copyright (c) 2023 MineDojo Team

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


## Contract fixtures

contracts/craftmax contains unchanged schema snapshots from softmax-universe/craftmax at edecb929852f09b835bfaa3220480ef2efede8a9 (spec/v0.1). AIDE CLI usage was checked against softmax-universe/aide-harness at aed968bd6d28cd81dd81c54accaff313a32beb89 (aide.2). No AIDE implementation is bundled.
