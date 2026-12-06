// Adapted from coworld-minecraft/game-pack/skills/mine-iron.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: mine iron | get iron | find iron
import { T, h, pick, danger, step, makeSpec, collect, progress } from './survival-toolbox.js';
export function policy(o, m) {
  const p = T.P(o), raw = o.items['minecraft:raw_iron'] || 0, ingot = o.items['minecraft:iron_ingot'] || 0;
  const have = p.smelt ? ingot : raw + ingot, goal = T.goal(o, m, have, 3, 32);
  if (m.a?._tag) return step(o, m.a);
  if (have >= goal.want) return { done: true };
  const unsafe = danger(o); if (unsafe) return { failed: unsafe };
  const stalled = progress(o, m, JSON.stringify(o.items)); if (stalled) return stalled;
  let spec;
  if (!pick(o, 'stone')) spec = makeSpec(o, 'minecraft:stone_pickaxe');
  else if (p.smelt && raw >= goal.want - ingot) spec = { kind: 'smelt', item: 'minecraft:raw_iron', count: Math.min(raw, goal.want - ingot), timeout: 60 };
  else spec = collect(o, /^minecraft:(iron_ore|deepslate_iron_ore)$/, Math.max(1, goal.want - raw - ingot));
  if (!spec) {
    if ((m.search = (m.search || 0) + 1) > 4) return { failed: 'none_found: no exposed iron after bounded search' };
    spec = { kind: 'explore', goal: o.own.pos.y > 16 ? 'descend' : 'search', y: 16, distance: 8, timeout: 60 };
  }
  return step(o, m.a ||= {}, spec);
}
