// Adapted from coworld-minecraft/game-pack/skills/follow-friend.js; see THIRD_PARTY_NOTICES.md.
// phrases: follow me | come with me | stay with me
import { T } from './_toolbox.js';
export function policy(obs, mem) {
  const P = T.P(obs);
  if (P.stop) {
    const r = T.run(mem.stop ??= {}, obs, { kind: 'stop', timeout: 10 });
    return r.running ? r.c : r.ok ? { done: true } : { failed: `${r.code}: ${r.note}` };
  }
  if (!P.player) return { failed: 'nobody to follow: supply the owner player ID' };
  mem.elapsed ??= 0;
  const seconds = P.seconds === undefined ? 60 : Math.min(60, P.seconds - mem.elapsed);
  const r = T.run(mem, obs, { kind: 'follow', player: P.player, dist: P.r ?? 3, seconds, timeout: 60 });
  if (r.running) return r.c;
  if (!r.ok) return { failed: `${r.code}: ${r.note}` };
  mem.elapsed += seconds;
  return P.seconds !== undefined && mem.elapsed >= P.seconds ? { done: true } : {};
}
