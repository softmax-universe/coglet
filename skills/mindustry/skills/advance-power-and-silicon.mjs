// phrases: set up silicon; advance power and silicon; make graphite; build power
import {distance, key, nearestSite, place, reserve} from '../_toolbox.mjs';
import {route} from './route-conveyor-belt.mjs';

export default function skill(obs, mem = {}) {
  const stable = ['copper', 'lead'].every(item => (obs.coreItems[item] ?? 0) >= 100 &&
    obs.productionRates?.[item]?.value > 0);
  if (!obs.core || !stable) return {act: [], mem};
  const act = [];
  let layout = obs;
  const owned = name => obs.buildings.find(b => b.team === obs.team && b.name === name && b.progress >= 1);
  const outputs = item => obs.buildings.filter(b => b.team === obs.team && b.progress >= 1 &&
    obs.context.outputItems?.[key(b)] === item);
  const factories = [
    ['combustion-generator', ['coal']], ['graphite-press', ['coal']], ['silicon-smelter', ['coal', 'sand']],
  ];
  const planned = {};
  for (const [name, inputs] of factories) {
    if (owned(name)) { planned[name] = owned(name); continue; }
    const p = nearestSite(layout, {x: obs.core.x + 5, y: obs.core.y + 4}, name, 5);
    if (!p) continue;
    const factory = place(name, p), target = {...p, name, size: obs.catalog.contentBlocks.find(b => b.name === name).size};
    let trial = reserve(layout, [factory]), routes = [], viable = true;
    for (const item of inputs) {
      let belts = [];
      for (const source of outputs(item).sort((a, b) => distance(a, p) - distance(b, p))) {
        belts = route(trial, source, target);
        if (belts.length) break;
      }
      if (!belts.length) { viable = false; break; }
      routes.push(...belts); trial = reserve(trial, belts);
    }
    if (!viable) continue;
    act.push(...routes, factory); layout = reserve(layout, [...routes, factory]); planned[name] = target;
  }
  const generator = planned['combustion-generator'], smelter = planned['silicon-smelter'];
  if (generator && smelter) {
    const center = {x: Math.round((generator.x + smelter.x) / 2), y: Math.round((generator.y + smelter.y) / 2)};
    const p = nearestSite(layout, center, 'power-node', 3);
    const range = obs.context.powerNodeRange ?? 6; // pinned native small power-node laserRange, in tiles
    if (p && [generator, smelter].every(b => Math.hypot(b.x - p.x, b.y - p.y) <= range)) {
      act.push(place('power-node', p), {type: 'configure', target: p,
        config: {kind: 'points', value: [generator.x - p.x, generator.y - p.y, smelter.x - p.x, smelter.y - p.y]}});
    }
  }
  return {act, mem: {...mem, blueprint: [...(mem.blueprint ?? []), ...act.filter(a => a.type === 'place')]}};
}
