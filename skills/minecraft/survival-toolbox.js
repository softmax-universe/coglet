// Strategy adaptations of coworld-minecraft/_toolbox.js. MIT: THIRD_PARTY_NOTICES.md.
import { T, h, wood } from './_toolbox.js';
import { hostilePattern } from './survival-contract.mjs';
export { T, h };
export const FOOD = /^minecraft:(bread|apple|baked_potato|carrot|cooked_(beef|porkchop|chicken|mutton|rabbit|cod|salmon)|beetroot|melon_slice)$/;
export const STONE = /^minecraft:(cobblestone|cobbled_deepslate|blackstone)$/;
export const HOSTILE = new RegExp(hostilePattern);
export const hostile = e => !e.player && HOSTILE.test(e.kind);
export const danger = o => o.own.hp < 8 ? 'hurt: retreat before continuing' : (o.entities || []).some(e => hostile(e) && e.dist < 6) ? 'hostile close: retreat first' : T.blocks(o).some(b => /^minecraft:(lava|water|fire|magma_block)$/.test(b.name) && b.dist < 4) ? 'liquid or fire close: stop' : null;
export const pick = (o, tier = 'wooden') => {
  const tiers = ['wooden', 'stone', 'iron', 'diamond', 'netherite'];
  return tiers.slice(tiers.indexOf(tier)).some(t => o.items[`minecraft:${t}_pickaxe`] > 0);
};
export function step(o, m, spec) {
  // Freeze a spec across terminal-act consumption, even if the inventory changed.
  m.spec ??= spec;
  const r = T.run(m, o, m.spec);
  if (r.running) return r.c;
  delete m.spec;
  return r.ok ? {} : { failed: `${r.code}: ${r.note}` };
}
export function once(o, m, spec) {
  if (m.done) return { done: true };
  const out = step(o, m, spec);
  if (!out.act && !out.failed && !m._tag) { m.done = true; return { done: true }; }
  return out;
}
export function seen(o, re) { return h.nearest(T.blocks(o), b => re.test(b.name)); }
export function collect(o, re, count) {
  const b = seen(o, re);
  return b ? { kind: 'collect', block: b.name, count: Math.min(64, count), timeout: 60 } : null;
}
export function makeSpec(o, item) {
  if (o.items[item]) return null;
  const tool = /^minecraft:(wooden|stone|iron|diamond)_(pickaxe|axe|sword|shovel|hoe)$/.exec(item);
  const craft = (item, count = 1) => ({ kind: 'craft', item, count, timeout: 60 });
  const plank = Object.keys(o.items).find(k => /_planks$/.test(k) && o.items[k] > 0);
  const log = Object.keys(o.items).find(k => wood(k) && o.items[k] > 0);
  const planks = h.count(o, /^minecraft:[a-z_]+_planks$/);
  const plankFromLog = log?.replace('minecraft:stripped_', 'minecraft:').replace(/_(log|stem)$/, '_planks');
  const needPlanks = n => planks >= n ? null : log ? craft(plankFromLog, Math.min(64, n - planks)) : collect(o, /^minecraft:[a-z_]+_(log|stem)$/, 4);
  if (!tool) return craft(item);
  const [, tier, kind] = tool, heads = { pickaxe: 3, axe: 3, sword: 2, shovel: 1, hoe: 2 }[kind];
  if ((o.items['minecraft:stick'] || 0) < (kind === 'sword' ? 1 : 2)) return needPlanks(2) || craft('minecraft:stick', 4);
  if (tier === 'wooden' && planks < heads) return needPlanks(heads);
  if (tier === 'stone' && h.count(o, STONE) < heads) return pick(o) ? collect(o, /^minecraft:(stone|deepslate)$/, heads - h.count(o, STONE)) : makeSpec(o, 'minecraft:wooden_pickaxe');
  if (!o.items['minecraft:crafting_table'] && !seen(o, /^minecraft:crafting_table$/)) return needPlanks(4) || craft('minecraft:crafting_table');
  return craft(item);
}
export function progress(o, m, value) {
  if (m.lastValue === value) m.stalled = (m.stalled || 0) + 1;
  else { m.stalled = 0; m.lastValue = value; }
  return m.stalled > 8 ? { failed: 'no_progress: inventory/position did not improve' } : null;
}
