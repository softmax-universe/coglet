// Parameter-dependent receipt checks. Structural schemas alone cannot prove an act's intent.
const axes = ['x', 'y', 'z'];
const key = p => axes.map(k => p[k]).join(',');
const air = block => ['minecraft:air', 'minecraft:cave_air', 'minecraft:void_air'].includes(block);
const same = (a, b) => axes.every(k => a[k] === b[k]);
export function intentCells(op, a) {
  if (!['mc.blueprint', 'mc.fill_area', 'mc.clear_area'].includes(op)) return null;
  const low = {}, high = {};
  if (op === 'mc.blueprint') {
    if ((a.shape === 'floor' && a.size.y !== 1) || (a.shape === 'wall' && a.size.z !== 1) || (a.shape === 'pillar' && (a.size.x !== 1 || a.size.z !== 1))) throw new Error('invalid blueprint dimensions');
    for (const k of axes) { low[k] = a[k]; high[k] = a[k] + a.size[k] - 1; }
  } else for (const k of axes) { low[k] = Math.min(a[k], a[k + '2']); high[k] = Math.max(a[k], a[k + '2']); }
  const volume = axes.reduce((n, k) => n * (high[k] - low[k] + 1), 1);
  if (volume > 96 || high.x > 30000000 || high.z > 30000000 || high.y > 2047) throw new Error('invalid composite bounds');
  const hollow = op === 'mc.blueprint' ? a.shape === 'hut' : a.hollow === true;
  const cells = [];
  for (let y = low.y; y <= high.y; y++) for (let x = low.x; x <= high.x; x++) for (let z = low.z; z <= high.z; z++) {
    const p = { x, y, z };
    if (!hollow || axes.some(k => p[k] === low[k] || p[k] === high[k])) cells.push(p);
  }
  if (op === 'mc.clear_area') cells.sort((a, b) => b.y - a.y || a.x - b.x || a.z - b.z);
  return cells;
}
export function validateIntent(receipt, op, payload) {
  const a = payload.args, e = receipt.evidence;
  const contradict = () => { throw new Error(`receipt contradicts ${op} intent`); };
  if (['mc.take', 'mc.store'].includes(op) && (receipt.status === 'done' || e.item !== undefined || e.count !== undefined)) {
    if (e.item !== a.item || !Number.isSafeInteger(e.count) || e.count < 1 || e.count > a.count || receipt.status === 'rejected') contradict();
  }
  if (receipt.status === 'done' && op === 'mc.goto' && a.x !== undefined) {
    if (Math.hypot(...axes.map(k => e.pos[k] - a[k])) > (a.r ?? 1)) contradict();
  }
  const cells = intentCells(op, a);
  if (cells && (receipt.status === 'done' || e.changed || e.skipped || e.completed !== undefined)) {
    if (!Array.isArray(e.changed) || !Array.isArray(e.skipped) || e.completed !== e.changed.length) contradict();
    if (receipt.status === 'rejected' && (e.changed.length || e.skipped.length)) contradict();
    const planned = new Set(cells.map(key)), seen = new Set();
    for (const change of e.changed) {
      const k = key(change.pos);
      if (!planned.has(k) || seen.has(k) || change.from === change.to) contradict();
      if (op === 'mc.clear_area' ? air(change.from) || !air(change.to) : !air(change.from) || change.to !== a.block) contradict();
      seen.add(k);
    }
    for (const skipped of e.skipped) {
      const k = key(skipped.pos);
      if (!planned.has(k) || seen.has(k) || (op === 'mc.clear_area' ? skipped.code === 'occupied' : skipped.code === 'already_air')) contradict();
      seen.add(k);
    }
    if (cells.slice(0, seen.size).some(p => !seen.has(key(p))) || (receipt.status === 'done' && seen.size !== cells.length)) contradict();
  }
  if (['mc.dig', 'mc.place'].includes(op) && (receipt.status === 'done' || e.changed !== undefined)) {
    if (!Array.isArray(e.changed) || e.changed.length !== (receipt.status === 'done' ? 1 : 0)) contradict();
    if (e.changed.length) {
      const c = e.changed[0];
      if (!same(c.pos, a) || c.from === c.to || (op === 'mc.place' ? !air(c.from) || c.to !== a.block : !air(c.to) || (a.expectedBlock !== undefined && c.from !== a.expectedBlock))) contradict();
    }
  }
  if (op === 'mc.collect' && (receipt.status === 'done' || e.changed !== undefined || e.skipped !== undefined || e.completed !== undefined)) {
    if (!Array.isArray(e.changed) || !Array.isArray(e.skipped) || e.completed !== e.changed.length || e.completed > a.count) contradict();
    if (receipt.status === 'rejected' && (e.changed.length || e.skipped.length || e.completed)) contradict();
    const seen = new Set();
    for (const c of e.changed) {
      if (seen.has(key(c.pos)) || c.from !== a.block || !air(c.to)) contradict();
      seen.add(key(c.pos));
    }
    for (const s of e.skipped) { if (seen.has(key(s.pos))) contradict(); seen.add(key(s.pos)); }
  }
}
