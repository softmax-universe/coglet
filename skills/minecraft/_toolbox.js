// Adapted from coworld-minecraft game-pack/skills/_toolbox.js and bot/sdk/controller.js.
// MIT provenance: THIRD_PARTY_NOTICES.md. CraftMax has terminal, not running, receipts.
export const h = {
  count: (o, re) => Object.entries(o.items || {}).reduce((n, [k, v]) => n + (re.test(k) ? v : 0), 0),
  nearest: (list, pred = () => true) => (list || []).filter(pred).sort((a, b) => a.dist - b.dist)[0],
};
export const T = {
  P: o => o.task?.params || {},
  blocks: o => (o.near || []).concat(o.view || []),
  run(m, o, spec) {
    if (!m._tag) {
      m._serial = (m._serial || 0) + 1;
      m._tag = `${o.task.id}:${o.sequence}:${m._serial}`;
      return { running: true, c: { act: { ...spec, tag: m._tag } } };
    }
    if (o.act?.tag !== m._tag) return { running: true, c: {} };
    delete m._tag;
    return { ok: o.act.status === 'done', code: o.act.code, note: o.act.note, evidence: o.act.evidence };
  },
  goal(o, m, have, dflt, max) {
    const P = T.P(o), total = P.total !== undefined;
    const n = total ? P.total : (P.count ?? dflt);
    if (!Number.isSafeInteger(n) || n < 1 || n > max) throw new Error(`count/total must be 1..${max}`);
    m.base ??= have;
    return { want: total ? n : m.base + n, n, gained: have - m.base, why: total ? '' : ` (gained ${Math.max(0, have - m.base)} of ${n})` };
  },
  away(o, distance, turn = 0) {
    // CraftMax does not observe yaw: choose deterministic cardinal search legs, never fake a heading.
    const dirs = [[1, 0], [0, 1], [-1, 0], [0, -1]], d = dirs[turn % dirs.length];
    return { kind: 'goto', x: o.own.pos.x + d[0] * distance, y: o.own.pos.y, z: o.own.pos.z + d[1] * distance, r: 2, timeout: 60 };
  },
  chest(o, p) {
    if (p.chest) return p.chest;
    const b = h.nearest(T.blocks(o), b => /^(minecraft:(chest|trapped_chest|barrel)|minecraft:[a-z_]*shulker_box)$/.test(b.name));
    return b?.pos;
  },
  retryable: r => r.code === 'no_path' || r.code === 'interrupted' || r.code === 'target_changed',
};
// Preserve namespaced IDs end to end. Do not turn modded blocks into Minecraft blocks.
export const resource = name => /^[a-z0-9_.-]+:[a-z0-9_./-]+$/.test(name);
export const wood = name => /^minecraft:[a-z_]+_(log|stem)$/.test(name);
export const placeable = name => /^minecraft:(dirt|cobblestone|stone|[a-z_]+_planks)$/.test(name);
export function shellCount(size) {
  return size.x * size.y * size.z - Math.max(0, size.x - 2) * Math.max(0, size.y - 2) * Math.max(0, size.z - 2);
}
