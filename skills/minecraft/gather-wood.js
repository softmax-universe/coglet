// Adapted from coworld-minecraft/game-pack/skills/gather-wood.js; see THIRD_PARTY_NOTICES.md.
// phrases: gather wood | get some wood | chop a tree
import { T, h, wood } from './_toolbox.js';
export function policy(obs, mem) {
  const have = Object.entries(obs.items).reduce((n, [k, v]) => n + (wood(k) ? v : 0), 0);
  const g = T.goal(obs, mem, have, 4, 64);
  if (have >= g.want && !mem.work?._tag) return { done: true };
  if (mem.mv) {
    const r = T.run(mem.mv, obs, mem.mvSpec);
    if (r.running) return r.c;
    mem.mv = null;
    if (!r.ok) return { failed: `${r.code}: ${r.note}${g.why}` };
    mem.moved = true; return {};
  }
  mem.work ??= {};
  if (!mem.block) {
    // CraftMax collect takes one exact visible resource, not coworld's synthetic 'logs'.
    const log = h.nearest(T.blocks(obs), b => wood(b.name));
    if (!log) return { failed: `none_found: no visible natural logs${g.why}` };
    mem.block = log.name;
    mem.before = have;
  }
  const r = T.run(mem.work, obs, { kind: 'collect', block: mem.block, count: Math.min(64, g.want - have), timeout: 60 });
  if (r.running) return r.c;
  mem.block = null;
  if (have >= g.want) return { done: true };
  if (r.ok && have > mem.before) return {};
  if ((r.code === 'not_in_claim' || T.retryable(r)) && !mem.moved) {
    mem.mv = {}; mem.mvSpec = T.away(obs, 8); return {};
  }
  return { failed: `${r.ok ? 'shortfall: no inventory gain' : `${r.code}: ${r.note}`}${g.why}` };
}
