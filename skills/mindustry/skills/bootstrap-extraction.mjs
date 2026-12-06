// phrases: mine copper to core; mine lead to core; mine coal to core; bootstrap extraction
import {distance, fits, footprint, key, order, place, reserve, sizeOf} from '../_toolbox.mjs';
import {route} from './route-conveyor-belt.mjs';

export default function skill(obs, mem = {}) {
  if (!obs.core) return {act: [], mem};
  const act = [];
  let layout = obs;
  const size = sizeOf(obs, 'mechanical-drill');
  if (!size) return {act, mem};
  for (const item of mem.item ? [mem.item] : ['copper', 'lead', 'coal']) {
    const ore = new Set((obs.ores.get(item) ?? []).map(key));
    const candidates = new Map();
    for (const patch of obs.ores.get(item) ?? []) for (const offset of footprint({x: 0, y: 0}, size)) {
      const p = {x: patch.x - offset.x, y: patch.y - offset.y};
      candidates.set(key(p), p);
    }
    for (const p of [...candidates.values()].sort((a, b) => distance(a, obs.core) - distance(b, obs.core) || order(a, b))) {
      if (!fits(layout, p, size)) continue;
      // Refuse mixed-ore footprints instead of guessing native dominant-ore ties.
      const cells = new Set(footprint(p, size).map(key));
      if (![...cells].some(k => ore.has(k)) || [...obs.ores].some(([name, points]) =>
        name !== item && points.some(t => cells.has(key(t))))) continue;
      const drill = place('mechanical-drill', p), reserved = reserve(layout, [drill]);
      const belts = route(reserved, {...p, size, name: 'mechanical-drill'}, obs.core);
      if (!belts.length) continue;
      act.push(...belts, drill); layout = reserve(layout, [...belts, drill]);
      break;
    }
  }
  return {act, mem: {...mem, blueprint: [...(mem.blueprint ?? []), ...act]}};
}
