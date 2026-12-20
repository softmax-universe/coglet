// phrases: route conveyor belt; connect belts; belt to core
import {key, directions, distance, footprint, perimeter, place, order} from '../_toolbox.mjs';

/** Deterministic A*; existing perpendicular belts may become straight junctions.
 * No router chains: only a source belt split gets a router. Full footprints are
 * obstacles, unknown terrain is impassable, and every path has unique tiles.
 */
export function route(obs, source, target) {
  if (!source || !target) return [];
  const goals = new Set(footprint(target, target.size ?? 1).map(key));
  const sourceCells = new Set(footprint(source, source.size ?? 1).map(key));
  const beltSource = ['conveyor', 'router', 'junction'].includes(source.name);
  const starts = beltSource ? [{x: source.x, y: source.y}] : perimeter({...source, size: source.size ?? 1});
  const open = [], best = new Map(), closed = new Set();
  let sequence = 0;
  const heuristic = p => Math.max(0, distance(p, target) - (target.size ?? 1));
  for (const p of starts) if (obs.ground.has(key(p)) && !obs.blocked.has(key(p)) && !obs.planTiles.has(key(p)) &&
      (!obs.occupancy.has(key(p)) || beltSource && key(p) === key(source))) {
    const n = {...p, dir: -1, g: 0, f: heuristic(p), prev: null, seq: sequence++};
    open.push(n); best.set(`${key(p)}:-1`, 0);
  }
  let end = null, visits = 0;
  while (open.length && visits++ < 32768) {
    open.sort((a, b) => a.f - b.f || a.g - b.g || order(a, b) || a.dir - b.dir || a.seq - b.seq);
    const n = open.shift(), state = `${key(n)}:${n.dir}`;
    if (closed.has(state)) continue;
    closed.add(state);
    if (goals.has(key(n))) { end = n; break; }
    const here = obs.occupancy.get(key(n));
    for (let dir = 0; dir < 4; dir++) {
      // Occupied crossing must leave in its incoming direction, not turn at a junction.
      if (here && key(n) !== key(source) && dir !== n.dir) continue;
      const [dx, dy] = directions[dir], p = {x: n.x + dx, y: n.y + dy};
      if (sourceCells.has(key(p)) || obs.blocked.has(key(p)) || obs.planTiles.has(key(p)) || !obs.ground.has(key(p))) continue;
      const b = obs.occupancy.get(key(p));
      if (b && !goals.has(key(p)) && !(b.team === obs.team && b.progress >= 1 &&
          (b.name === 'conveyor' && (b.rotation === dir || b.rotation % 2 !== dir % 2) || b.name === 'junction'))) continue;
      // Avoid revisiting any tile even through a different heading.
      let ancestor = n, loop = false;
      while (ancestor) { if (key(ancestor) === key(p)) { loop = true; break; } ancestor = ancestor.prev; }
      if (loop) continue;
      const g = n.g + (b && !goals.has(key(p)) ? 3 : 1), id = `${key(p)}:${dir}`;
      if (g >= (best.get(id) ?? Infinity)) continue;
      best.set(id, g); open.push({...p, dir, g, f: g + heuristic(p), prev: n, seq: sequence++});
    }
  }
  if (!end) return [];
  const path = [];
  while (end) { path.push(end); end = end.prev; }
  path.reverse();
  const acts = [];
  for (let i = 0; i < path.length - 1; i++) {
    const p = path[i], rotation = path[i + 1].dir, b = obs.occupancy.get(key(p));
    if (!b) acts.push(place('conveyor', p, rotation));
    else if (b.name === 'conveyor' && b.rotation !== rotation) {
      const block = i === 0 ? 'router' : 'junction';
      if (!obs.catalog.contentBlocks?.some(v => v.name === block && v.buildable)) return [];
      acts.push(place(block, p, rotation));
    }
  }
  // Downstream first prevents partial routes spilling into unfinished upstream work.
  return acts.reverse();
}
export default function skill(obs, mem = {}) {
  return {act: route(obs, mem.source, mem.target ?? obs.core), mem};
}
