// Adapted from coworld-minecraft/game-pack/skills/unstick.js; see THIRD_PARTY_NOTICES.md.
// phrases: i am stuck | get unstuck | unstick
import { T } from './_toolbox.js';
export function policy(obs, mem) {
  mem.tries ??= 0;
  if (!mem.spec) { mem.spec = T.away(obs, 6, mem.tries); mem.from = { ...obs.own.pos }; }
  const r = T.run(mem, obs, mem.spec);
  if (r.running) return r.c;
  const p = obs.own.pos, moved = Math.hypot(p.x - mem.from.x, p.z - mem.from.z) + Math.abs(p.y - mem.from.y);
  if (r.ok || moved > 3) return { done: true };
  if (T.retryable(r) && ++mem.tries < 3) { mem.spec = null; return {}; }
  return { failed: `${r.code}: ${r.note}` };
}
