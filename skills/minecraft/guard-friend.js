// Adapted from coworld-minecraft/game-pack/skills/guard-friend.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: guard me | keep watch | watch my back
import { T, h, hostile, step, once } from './survival-toolbox.js';
export function policy(o, m) {
  if (T.P(o).stop) return once(o, m.stop ||= {}, { kind: 'stop', timeout: 10 });
  if (m.a?._tag) return step(o, m.a);
  const owner = o.entities.find(e => e.isOwner), foe = h.nearest(o.entities, e => hostile(e) && (e.dist < 12 || owner && Math.hypot(e.pos.x-owner.pos.x, e.pos.y-owner.pos.y, e.pos.z-owner.pos.z) < 12));
  if (foe) {
    if (o.own.hp < 8) return { failed: 'too_hurt: stop guarding and flee' };
    return step(o, m.a ||= {}, { kind: 'attack', mob: foe.kind, timeout: 20 });
  }
  const player = T.P(o).player || owner?.player;
  if (!player) return { failed: 'owner not visible: supply a player ID' };
  return step(o, m.a ||= {}, { kind: 'follow', player, dist: T.P(o).r || 4, seconds: 30, timeout: 30 });
}
