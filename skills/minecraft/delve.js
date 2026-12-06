// Adapted from coworld-minecraft/game-pack/skills/delve.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: find diamonds | get diamonds | tech tree diamonds | delve
import { T, h, FOOD, danger, step } from './survival-toolbox.js';
import { policy as tree } from './tech-tree.js';
export function policy(o, m) {
  m.entry ||= { ...o.own.pos };
  m.trail ||= [];
  if (m.a?._tag) {
    const r = step(o, m.a);
    return r;
  }
  // Inventory-judged completion still consumes any pending tree receipt first.
  const goal = T.P(o).goal || 'diamond', count = T.P(o).count || (goal === 'diamond_pickaxe' ? 3 : 1);
  if (!m.tree?.a?._tag && (goal === 'diamond' ? (o.items['minecraft:diamond'] || 0) >= count : !!o.items['minecraft:diamond_pickaxe'])) return { done: true };
  if (m.tree?.a?._tag) return tree({ ...o, task: { ...o.task, params: { goal, count } } }, m.tree);
  const unsafe = danger(o), food = h.count(o, FOOD);
  if (m.retreat || unsafe || !food || !o.items['minecraft:torch']) {
    m.retreat ||= unsafe || 'supplies exhausted';
    if (Math.hypot(o.own.pos.x-m.entry.x, o.own.pos.y-m.entry.y, o.own.pos.z-m.entry.z) < 2) return { failed: `retreated: ${m.retreat}; resupply before another expedition` };
    // Follow known waypoints rather than inventing an ascent through terrain.
    let waypoint = m.trail.pop();
    while (waypoint && Math.hypot(o.own.pos.x-waypoint.x, o.own.pos.y-waypoint.y, o.own.pos.z-waypoint.z) < 2) waypoint = m.trail.pop();
    waypoint ||= m.entry;
    return step(o, m.a ||= {}, { kind: 'goto', ...waypoint, r: 1, timeout: 60 });
  }
  const p = o.own.pos;
  if (!m.lamp || Math.hypot(p.x-m.lamp.x, p.y-m.lamp.y, p.z-m.lamp.z) >= 8) {
    // Persist a bounded return trail; body owns torch reach and placement rails.
    m.trail.push({ ...p }); m.trail = m.trail.slice(-24); m.lamp = { ...p };
    return step(o, m.a ||= {}, { kind: 'torch', ...p, timeout: 20 });
  }
  return tree({ ...o, task: { ...o.task, params: { goal, count } } }, m.tree ||= {});
}
