// Adapted from coworld-minecraft/game-pack/skills/flee-and-return.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: run away | flee | get away
import { T, h, hostile, step } from './survival-toolbox.js';
export function policy(o, m) {
  m.home ||= { ...o.own.pos };
  if (m.a?._tag) { const r = step(o, m.a); if (!m.a._tag && !r.failed && m.returning) m.done = true; return r; }
  if (m.done) return { done: true };
  const foe = h.nearest(o.entities, e => hostile(e) && e.dist < 16);
  if (foe && !m.returning) {
    if ((m.legs = (m.legs || 0) + 1) > 6) return { failed: 'no_safe_route: threats remain after six escape legs' };
    const p = o.own.pos, dx = p.x - foe.pos.x, dz = p.z - foe.pos.z, len = Math.hypot(dx, dz) || 1;
    return step(o, m.a ||= {}, { kind: 'goto', x: p.x + Math.round((dx || (!dz ? 1 : 0)) / len * 16), y: p.y, z: p.z + Math.round(dz / len * 16), r: 2, timeout: 60 });
  }
  // Never deliberately return to a home location with a currently visible hostile nearby.
  if (o.entities.some(e => hostile(e) && Math.hypot(e.pos.x-m.home.x, e.pos.y-m.home.y, e.pos.z-m.home.z) < 12)) return { failed: 'unsafe_home: wait for the threat to leave before returning' };
  m.returning = true;
  return step(o, m.a ||= {}, { kind: 'goto', ...m.home, r: 2, timeout: 60 });
}
