// phrases: fix broken belts; repair damaged base; rebuild breached walls; recover ruins
import {fits, key, nearestSite, place, reserve, sizeOf} from '../_toolbox.mjs';

const priority = name => name.includes('wall') ? 0 : name.endsWith('-drill') ? 1 : name === 'conveyor' ? 2 : 3;
export default function skill(obs, mem = {}) {
  const act = [];
  let layout = obs;
  // A saved explicit blueprint distinguishes destroyed structures from never-built tiles.
  for (const a of [...(mem.blueprint ?? [])].filter(a => a.type === 'place')
    .sort((a, b) => priority(a.block) - priority(b.block) || a.target.y - b.target.y || a.target.x - b.target.x)) {
    const b = layout.occupancy.get(key(a.target));
    if (b?.name === a.block) continue;
    if (fits(layout, a.target, sizeOf(obs, a.block))) { act.push(a); layout = reserve(layout, [a]); }
  }
  for (const b of obs.buildings.filter(b => b.team === 0 && !b.name.startsWith('core-') &&
    obs.context.recoverableRuins?.includes(key(b)))) {
    // Selected metadata must attest native breakability; invalid-break is still terminal.
    act.push({type: 'deconstruct', target: {x: b.x, y: b.y}});
  }
  // Placement is not healing. Use powered native menders; never replace a damaged
  // friendly building and pretend it was repaired by buildBlock.
  const targets = [...obs.damaged].sort((a, b) => priority(a.name) - priority(b.name) || a.health - b.health);
  for (const target of targets) {
    if (obs.buildings.some(b => b.team === obs.team && b.name === 'mender' &&
      Math.hypot(b.x - target.x, b.y - target.y) <= 5)) continue;
    const p = nearestSite(layout, target, 'mender', 2);
    if (p && obs.context.poweredTiles?.includes(key(p))) {
      const a = place('mender', p); act.push(a); layout = reserve(layout, [a]);
    }
  }
  return {act, mem};
}
