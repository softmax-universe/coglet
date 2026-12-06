// Adapted from coworld-minecraft/game-pack/skills/go-to.js; see THIRD_PARTY_NOTICES.md.
// phrases: come here | go to | come to me
import { T } from './_toolbox.js';
export function policy(obs, mem) {
  const P = T.P(obs);
  if (P.gentle) return { failed: 'unsupported: CraftMax does not advertise gentle navigation' };
  if (!mem.spec) {
    if (P.x !== undefined || P.y !== undefined || P.z !== undefined) mem.spec = { kind: 'goto', x: P.x, y: P.y ?? obs.own.pos.y, z: P.z };
    else if (P.player) mem.spec = { kind: 'goto', player: P.player };
    else if (obs.owner.online && obs.owner.pos) mem.spec = { kind: 'goto', ...obs.owner.pos };
    else return { failed: 'nobody to go to: pass coordinates or a player' };
    if (P.r !== undefined) mem.spec.r = P.r;
    mem.spec.timeout = P.timeout ?? 60;
  }
  const r = T.run(mem, obs, mem.spec);
  return r.running ? r.c : r.ok ? { done: true } : { failed: `${r.code}: ${r.note}` };
}
