// Adapted from coworld-minecraft/game-pack/skills/scout-stash.js (Voyager useChest).
// See THIRD_PARTY_NOTICES.md. Only reachable, authorized chest-backed stash/fetch.
// phrases: stash items | put it in a chest | get it from the chest
import { T } from './_toolbox.js';
export function policy(obs, mem) {
  const P = T.P(obs);
  if (!['stash', 'fetch'].includes(P.mode)) return { failed: 'unsupported: Wave 1 scout-stash supports stash or fetch; no hidden exploration/crafting' };
  if (!P.item) return { failed: 'missing_materials: supply a namespaced item' };
  mem.chest ??= T.chest(obs, P);
  if (!mem.chest) return { failed: 'none_found: no observed chest; supply chest coordinates (no auto-craft)' };
  mem.want ??= P.count ?? (P.mode === 'stash' ? obs.items[P.item] || 0 : 1);
  if (mem.want < 1) return { failed: `no_item: not carrying ${P.item}` };
  mem.moved ??= 0;
  if (mem.moved >= mem.want) return { done: true };
  if (!mem.arrived) {
    const r = T.run(mem.nav ??= {}, obs, { kind: 'goto', ...mem.chest, r: 2, timeout: 60 });
    if (r.running) return r.c;
    if (!r.ok) {
      if (T.retryable(r) && !mem.retried) { mem.retried = true; return {}; }
      return { failed: `${r.code}: ${r.note}` };
    }
    mem.arrived = true; return {};
  }
  mem.requested = Math.min(64, mem.want - mem.moved);
  const r = T.run(mem.transfer ??= {}, obs, { kind: P.mode === 'stash' ? 'store' : 'take', ...mem.chest, item: P.item, count: mem.requested, timeout: 40 });
  if (r.running) return r.c;
  if (!r.ok) {
    // Validated non-success evidence can still confirm a committed transfer.
    mem.moved += r.evidence.count || 0;
    return { failed: `${r.code}: ${r.note} (${mem.moved} confirmed moved)` };
  }
  if (r.evidence.item !== P.item || r.evidence.count > mem.requested) return { failed: 'invalid_receipt: transfer does not match requested item/count' };
  mem.moved += r.evidence.count;
  return mem.moved >= mem.want ? { done: true } : {};
}
