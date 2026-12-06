// phrases: wall off the north; wall off the south; wall off the east; wall off the west; build defense perimeter
import {directions, distance, fits, place, reserve, sizeOf} from '../_toolbox.mjs';

export default function skill(obs, mem = {}) {
  if (!obs.core) return {act: [], mem};
  const threat = [...obs.enemies, ...(obs.context.enemySpawns ?? [])]
    .sort((a, b) => distance(a, obs.core) - distance(b, obs.core) || a.y - b.y || a.x - b.x)[0];
  let facing = {east: 0, north: 1, west: 2, south: 3}[mem.direction];
  if (facing === undefined && threat) {
    const dx = threat.x - obs.core.x, dy = threat.y - obs.core.y;
    facing = Math.abs(dx) > Math.abs(dy) ? dx >= 0 ? 0 : 2 : dy >= 0 ? 1 : 3;
  }
  // No invented spawn direction when neither an order nor threat is observed.
  if (facing === undefined) return {act: [], mem};
  const [dx, dy] = directions[facing], act = [];
  let layout = obs;
  const air = obs.enemies.some(e => obs.context.flyingUnits?.includes(e.name));
  const choices = air ? ['scatter', 'duo'] : (obs.coreItems.graphite ?? 0) >= 30 ? ['salvo', 'duo'] : ['duo'];
  // Wall before turrets, but leave two access/ammo lanes rather than seal the core.
  for (let i = -6; i <= 6; i++) {
    if (i === -3 || i === 3) continue;
    const p = {x: obs.core.x + dx * 9 - dy * i, y: obs.core.y + dy * 9 + dx * i};
    if (fits(layout, p, sizeOf(obs, 'copper-wall'))) {
      const a = place('copper-wall', p); act.push(a); layout = reserve(layout, [a]);
    }
  }
  for (const i of [-5, 0, 5]) for (const name of choices) {
    const p = {x: obs.core.x + dx * 6 - dy * i, y: obs.core.y + dy * 6 + dx * i};
    if (!fits(layout, p, sizeOf(obs, name))) continue;
    const a = place(name, p, facing); act.push(a); layout = reserve(layout, [a]); break;
  }
  return {act, mem: {...mem, blueprint: [...(mem.blueprint ?? []), ...act],
    deadlineTick: obs.waveCountdown == null ? null : obs.stateVersion + obs.waveCountdown}};
}
