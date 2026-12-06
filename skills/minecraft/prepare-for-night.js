// Adapted from coworld-minecraft/game-pack/skills/prepare-for-night.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: prepare for night | get ready for night | find shelter | get to safety
import { T, h, FOOD, step } from './survival-toolbox.js';
import { policy as shelter } from './build-shelter.js';
export function policy(o, m) {
  if (m.a?._tag) {
    const r = step(o, m.a);
    if (!m.a._tag && !r.failed) {
      if (m.stage === 'sleep') m.done = true;
      else if (m.stage === 'navigate') m.stage = 'at-bed';
    }
    return r;
  }
  if (m.done) return { done: true };
  // A newly visible bed must not bypass a nested shelter terminal receipt.
  if (m.shelter?.build?._tag || m.shelter?.gather?._tag) return shelter(o, m.shelter);
  if (o.own.food !== undefined && o.own.food < 16 && !m.ate) {
    const item = Object.keys(o.items).find(k => FOOD.test(k) && o.items[k] > 0);
    if (item) { m.ate = true; return step(o, m.a ||= {}, { kind: 'eat', item, timeout: 30 }); }
  }
  const bed = h.nearest(T.blocks(o), b => /^minecraft:[a-z_]+_bed$/.test(b.name));
  if (bed) {
    if (m.stage !== 'at-bed') { m.stage = 'navigate'; return step(o, m.a ||= {}, { kind: 'goto', ...bed.pos, r: 2, timeout: 40 }); }
    m.stage = 'sleep';
    return step(o, m.a ||= {}, { kind: 'sleep', ...bed.pos, timeout: 30 });
  }
  // No invented daylight. No sunrise dismantling without ownership evidence.
  return shelter(o, m.shelter ||= {});
}
