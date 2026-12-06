// Adapted from coworld-minecraft/game-pack/skills/seal_lava.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: block off the lava | seal the lava | cover the lava | seal off the lava | stop the lava | block the lava | cover the water | seal the water
import { T, h, step, progress } from './survival-toolbox.js';
export function policy(o, m) {
  if (m.a?._tag) return step(o, m.a);
  const p = T.P(o), liquid = `minecraft:${p.liquid || 'lava'}`, radius = p.radius || 6;
  const cells = T.blocks(o).filter(b => b.name === liquid && b.dist <= radius);
  if (!cells.length) return o.truncated ? { failed: 'incomplete_observation: cannot establish liquid coverage' } : { done: true };
  // Frozen mc.place only proves air->block. Cap observed air ABOVE liquid,
  // never pretend that it can replace liquid or stop an unseen underground flow.
  const cap = cells.map(b => ({ x: b.pos.x, y: b.pos.y + 1, z: b.pos.z }));
  const at = q => T.blocks(o).find(b => ['x','y','z'].every(k => b.pos[k] === q[k]));
  const block = p.block || 'minecraft:cobblestone';
  const missing = cap.find(q => at(q)?.name !== block);
  if (!missing) return o.truncated ? { failed: 'incomplete_observation: cannot establish liquid coverage' } : { done: true };
  if (at(missing)?.name !== 'minecraft:air') return { failed: 'unsafe_or_unobserved: need explicitly observed air above liquid' };
  if (!o.items[block]) return { failed: 'no_blocks: run mine-stone first' };
  if (Math.hypot(o.own.pos.x-missing.x, o.own.pos.z-missing.z) < 2) return { failed: 'unsafe_position: stand back from liquid before capping' };
  const stalled = progress(o, m, JSON.stringify(T.blocks(o))); if (stalled) return stalled;
  return step(o, m.a ||= {}, { kind: 'place', block, ...missing, timeout: 30 });
}
