// Adapted from coworld-minecraft build-shelter.js / _toolbox.js blueprint chain.
// See THIRD_PARTY_NOTICES.md. CraftMax has no build_sites query or crafting actuator.
// phrases: build a shelter | build a house | build a hut
import { T, placeable, shellCount } from './_toolbox.js';
const AIR = new Set(['minecraft:air', 'minecraft:cave_air']);
export function policy(obs, mem) {
  const P = T.P(obs), shape = P.blueprint ?? 'hut', width = P.size ?? 4;
  const size = shape === 'floor' ? { x: width, y: 1, z: width } : shape === 'wall' ? { x: width, y: 3, z: 1 } : shape === 'pillar' ? { x: 1, y: width, z: 1 } : { x: width, y: 4, z: width };
  if (size.x * size.y * size.z > 96 || (shape === 'hut' && width < 3)) return { failed: 'invalid_region: blueprint envelope must fit 96 cells; huts need width >=3' };
  if (P.light) return { failed: 'unsupported: no CraftMax torch actuator' };
  mem.block ??= P.block || Object.keys(obs.items).filter(placeable).sort((a, b) => obs.items[b] - obs.items[a] || a.localeCompare(b))[0] || 'minecraft:dirt';
  if (!mem.site) {
    if (P.x !== undefined && P.y !== undefined && P.z !== undefined) mem.site = { x: P.x, y: P.y, z: P.z };
    else {
      const seen = new Map(T.blocks(obs).map(b => [`${b.pos.x},${b.pos.y},${b.pos.z}`, b.name]));
      const p = obs.own.pos;
      for (const [dx, dz] of [[1, 0], [-width, 0], [0, 1], [0, -width]]) {
        const site = { x: p.x + dx, y: p.y, z: p.z + dz };
        let clear = true;
        for (let x = 0; x < size.x; x++) for (let y = 0; y < size.y; y++) for (let z = 0; z < size.z; z++) {
          if (!AIR.has(seen.get(`${site.x + x},${site.y + y},${site.z + z}`))) clear = false;
        }
        if (clear) { mem.site = site; break; }
      }
      if (!mem.site) return { failed: 'no_visible_site: need a fully observed empty site or explicit x,y,z; unknown cells are not air' };
    }
  }
  const need = shape === 'hut' ? shellCount(size) : size.x * size.y * size.z;
  if (mem.build?._tag) {
    const r = T.run(mem.build, obs, {});
    if (r.running) return r.c;
    return r.ok && r.evidence.completed === need && r.evidence.changed.length === need && !r.evidence.skipped.length ? { done: true } : { failed: `${r.ok ? 'shortfall' : r.code}: ${r.note || 'blueprint did not confirm every cell'}` };
  }
  const have = obs.items[mem.block] || 0;
  if (have < need || mem.gather?._tag) {
    mem.gather ??= {};
    if (!mem.gather._tag) mem.before = have;
    const r = T.run(mem.gather, obs, { kind: 'collect', block: mem.block, count: Math.min(64, Math.max(1, need - have)), timeout: 60 });
    if (r.running) return r.c;
    return !r.ok ? { failed: `${r.code}: ${r.note}` } : have <= mem.before ? { failed: 'shortfall: collection did not increase building material' } : {};
  }
  return T.run(mem.build ??= {}, obs, { kind: 'blueprint', shape, ...mem.site, size, block: mem.block, timeout: 60 }).c;
}
