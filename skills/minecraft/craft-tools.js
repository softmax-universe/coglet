// Adapted from coworld-minecraft/game-pack/skills/craft-tools.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: craft tools | make a pickaxe | make tools
import { T, step, makeSpec, progress } from './survival-toolbox.js';
export function policy(o, m) {
  const p = T.P(o), tier = p.tier || 'wooden', kinds = p.kinds || ['pickaxe', 'axe', 'sword'];
  if (m.a?._tag) return step(o, m.a);
  const missing = kinds.map(k => `minecraft:${tier}_${k}`).find(k => !o.items[k]);
  if (!missing) return { done: true };
  const stalled = progress(o, m, JSON.stringify(o.items)); if (stalled) return stalled;
  const spec = makeSpec(o, missing);
  return spec ? step(o, m.a ||= {}, spec) : { failed: 'missing_materials: no visible resources for tools' };
}
