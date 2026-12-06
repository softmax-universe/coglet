// phrases: ammo the scatters; supply turret ammo; feed the duos; clear jammed belts
import {distance, fits, key, perimeter, place, reserve, sizeOf} from '../_toolbox.mjs';
import {route} from './route-conveyor-belt.mjs';

const ammo = {duo: ['copper', 'graphite'], scatter: ['lead'], salvo: ['graphite', 'copper']};
export default function skill(obs, mem = {}) {
  const act = [];
  let layout = obs;
  const hungry = obs.buildings.filter(b => b.team === obs.team && ammo[b.name] && b.ammo < 5 &&
    (!mem.turret || b.name === mem.turret)).sort((a, b) => a.ammo - b.ammo || a.y - b.y || a.x - b.x);
  for (const turret of hungry) {
    let connected = false;
    for (const item of ammo[turret.name]) {
      // Native snapshots do not expose a drill's dominant ore; selected production
      // metadata identifies actual output. Do not infer it from inventory alone.
      const sources = obs.buildings.filter(b => b.team === obs.team &&
        obs.context.outputItems?.[key(b)] === item).sort((a, b) => distance(a, turret) - distance(b, turret));
      for (const source of sources) {
        const belts = route(layout, source, turret);
        if (!belts.length) continue;
        act.push(...belts); layout = reserve(layout, belts); connected = true; break;
      }
      if (connected) break;
      // Cores do not dump into conveyors. An item-selected unloader is required.
      if (!obs.core || (obs.coreItems[item] ?? 0) <= 0) continue;
      const itemId = obs.catalog.items?.indexOf(item);
      if (!(itemId >= 0) || !sizeOf(obs, 'unloader')) continue;
      for (const p of perimeter(obs.core).sort((a, b) => distance(a, turret) - distance(b, turret))) {
        if (!fits(layout, p, sizeOf(obs, 'unloader'))) continue;
        const unload = place('unloader', p), planned = reserve(layout, [unload]);
        const belts = route(planned, {...p, size: 1, name: 'unloader'}, turret);
        if (!belts.length) continue;
        const config = {type: 'configure', target: p, config: {kind: 'scalar', type: 2, value: itemId}};
        act.push(...belts, unload, config); layout = reserve(layout, [...belts, unload]); connected = true; break;
      }
      if (connected) break;
    }
  }
  // Only reset explicitly diagnosed jammed friendly conveyors, never random cargo.
  for (const b of obs.buildings.filter(b => b.team === obs.team && b.name === 'conveyor' &&
    obs.context.jammedBelts?.includes(key(b)))) {
    if (act.some(a => a.target && key(a.target) === key(b))) continue;
    act.push({type: 'deconstruct', target: {x: b.x, y: b.y}}, place('conveyor', b, b.rotation));
  }
  return {act, mem};
}
