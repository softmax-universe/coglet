// Adapted from coworld-minecraft/game-pack/skills/fight-hostile.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: fight | kill that | attack the monster
import { T, h, hostile, step, progress } from './survival-toolbox.js';
export function policy(o, m) {
  if (m.a?._tag) return step(o, m.a);
  const foe = h.nearest(o.entities, e => hostile(e) && (!T.P(o).target || e.kind === T.P(o).target));
  if (!foe) return { done: true };
  if (o.own.hp < 8) return { failed: 'too_hurt: flee and eat before fighting' };
  const stalled = progress(o, m, JSON.stringify(o.entities)); if (stalled) return stalled;
  return step(o, m.a ||= {}, { kind: 'attack', mob: foe.kind, timeout: 30 });
}
