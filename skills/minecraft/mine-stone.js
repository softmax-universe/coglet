// Adapted from coworld-minecraft/game-pack/skills/mine-stone.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: mine stone | get cobblestone | dig some stone
import { T, h, STONE, pick, step, makeSpec, collect, progress } from './survival-toolbox.js';
export function policy(o, m) {
  const have = h.count(o, STONE), goal = T.goal(o, m, have, 8, 256);
  if (m.a?._tag) return step(o, m.a);
  if (have >= goal.want) return { done: true };
  const stalled = progress(o, m, have); if (stalled) return stalled;
  const spec = !pick(o) ? makeSpec(o, 'minecraft:wooden_pickaxe') : collect(o, /^minecraft:(stone|deepslate)$/, goal.want - have);
  if (spec) return step(o, m.a ||= {}, spec);
  if ((m.search = (m.search || 0) + 1) <= 2) return step(o, m.a ||= {}, T.away(o, 16, m.search));
  return { failed: 'none_found: no visible natural stone' };
}
