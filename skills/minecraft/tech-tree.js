// Adapted from coworld-minecraft/game-pack/skills/tech-tree.js; MIT: THIRD_PARTY_NOTICES.md.
// Voyager's inventory-judged wood -> stone -> iron -> diamond stages.
// phrases: make an iron pickaxe | make a stone pickaxe | make a wooden pickaxe | tech tree
import { T, h, STONE, pick, danger, step, makeSpec, collect, progress } from './survival-toolbox.js';
export function policy(o, m) {
  const p = T.P(o), goal = p.goal || 'diamond_pickaxe', count = p.count || (goal === 'diamond' ? 1 : 3);
  if (m.a?._tag) return step(o, m.a);
  const tier = goal.split('_')[0];
  if (goal === 'diamond' ? (o.items['minecraft:diamond'] || 0) >= count : pick(o, tier)) return { done: true };
  const unsafe = danger(o); if (unsafe) return { failed: unsafe };
  const stalled = progress(o, m, JSON.stringify(o.items) + o.own.pos.y); if (stalled) return stalled;
  let spec;
  if (!pick(o)) spec = makeSpec(o, 'minecraft:wooden_pickaxe');
  else if (!pick(o, 'stone')) spec = makeSpec(o, 'minecraft:stone_pickaxe');
  else if (!pick(o, 'iron')) {
    const bars = o.items['minecraft:iron_ingot'] || 0, raw = o.items['minecraft:raw_iron'] || 0;
    if (bars >= 3) spec = makeSpec(o, 'minecraft:iron_pickaxe');
    else if (raw) spec = { kind: 'smelt', item: 'minecraft:raw_iron', count: Math.min(3 - bars, raw), timeout: 60 };
    else spec = collect(o, /^minecraft:(iron_ore|deepslate_iron_ore)$/, 3 - bars);
  } else {
    const want = goal === 'diamond' ? count : 3, gems = o.items['minecraft:diamond'] || 0;
    if (gems >= want && goal !== 'diamond') spec = makeSpec(o, 'minecraft:diamond_pickaxe');
    else spec = collect(o, /^minecraft:(diamond_ore|deepslate_diamond_ore)$/, want - gems);
  }
  if (!spec) {
    if ((m.search = (m.search || 0) + 1) > 6) return { failed: 'none_found: tech tree exhausted visible-resource search' };
    const y = pick(o, 'iron') ? -54 : 16;
    spec = { kind: 'explore', goal: o.own.pos.y > y ? 'descend' : 'search', y, distance: 8, timeout: 60 };
  }
  return step(o, m.a ||= {}, spec);
}
