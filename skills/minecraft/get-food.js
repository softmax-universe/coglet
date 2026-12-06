// Adapted from coworld-minecraft/game-pack/skills/get-food.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: get food | find food | cook the meat | plant seeds
import { T, h, FOOD, step, progress } from './survival-toolbox.js';
export function policy(o, m) {
  const p = T.P(o), how = p.how || 'harvest', count = p.count || 4;
  if (m.a?._tag) {
    const r = step(o, m.a);
    if (!m.a._tag && !r.failed && m.planting) { m.sown = (m.sown || 0) + 1; m.planting = false; }
    return r;
  }
  // Harvest can gather a raw ingredient (wheat/potato), not an immediately edible
  // food. Judge that requested crop's gain, otherwise a successful harvest loops.
  const have = how === 'harvest' ? (o.items[p.crop || 'minecraft:carrot'] || 0) : h.count(o, FOOD); m.base ??= have;
  if (how !== 'sow' && have >= m.base + count || how === 'sow' && (m.sown || 0) >= count) return { done: true };
  if (o.own.hp < 6) return { failed: 'too_hurt: eat and rest first' };
  const stalled = progress(o, m, JSON.stringify(o.items)); if (stalled) return stalled;
  let spec;
  if (how === 'cook') {
    const item = Object.keys(o.items).find(k => /^minecraft:(beef|porkchop|chicken|mutton|rabbit|cod|salmon|potato)$/.test(k) && o.items[k] > 0);
    if (!item) return { failed: 'missing_materials: no raw food to cook' };
    spec = { kind: 'smelt', item, count: Math.min(count, o.items[item]), timeout: 60 };
  } else if (how === 'sow') {
    const soil = h.nearest(T.blocks(o), b => /^minecraft:(dirt|grass_block)$/.test(b.name) && T.blocks(o).some(above => above.pos.x === b.pos.x && above.pos.z === b.pos.z && above.pos.y === b.pos.y + 1 && above.name === 'minecraft:air'));
    const seed = p.seed || Object.keys(o.items).find(k => /^minecraft:(wheat_seeds|beetroot_seeds|carrot|potato)$/.test(k) && o.items[k] > 0);
    if (!soil || !seed) return { failed: 'missing_materials: need visible soil and seeds' };
    // Count successful planting only after a terminal receipt, not dispatch.
    m.planting = true;
    return plant(o, m, { kind: 'till_sow', ...soil.pos, seed, timeout: 40 });
  } else spec = { kind: 'harvest', crop: p.crop || 'minecraft:carrot', count: Math.min(64, m.base + count - have), timeout: 60 };
  return step(o, m.a ||= {}, spec);
}
function plant(o, m, spec) { return step(o, m.a ||= {}, spec); }
