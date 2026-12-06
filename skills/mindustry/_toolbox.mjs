// Local strategy conventions, not a new mindister wire schema.
export const key = p => `${p.x},${p.y}`;
export const distance = (a, b) => Math.abs(a.x - b.x) + Math.abs(a.y - b.y);
export const directions = [[1, 0], [0, 1], [-1, 0], [0, -1]];
export const order = (a, b) => a.y - b.y || a.x - b.x;
export function footprint(p, size = 1) {
  const cells = [], offset = Math.floor((size - 1) / 2);
  for (let y = p.y - offset; y < p.y - offset + size; y++)
    for (let x = p.x - offset; x < p.x - offset + size; x++) cells.push({x, y});
  return cells;
}
export function neighbors(p) {
  return directions.map(([dx, dy]) => ({x: p.x + dx, y: p.y + dy}));
}
export function blockInfo(obs, name) { return obs.catalog.contentBlocks?.find(b => b.name === name); }
export function sizeOf(obs, name) {
  const b = blockInfo(obs, name);
  return b?.buildable === true ? b.size : null;
}
export function fits(obs, p, size = 1, reserved = new Set()) {
  if (!Number.isInteger(size) || size < 1 || size > 32) return false;
  return footprint(p, size).every(t => obs.ground.has(key(t)) && !obs.occupancy.has(key(t)) &&
    !obs.blocked.has(key(t)) && !obs.planTiles?.has(key(t)) && !reserved.has(key(t)));
}
export function place(block, p, rotation = 0) { return {type: 'place', target: {x: p.x, y: p.y}, block, rotation}; }
export function reserve(obs, acts) {
  const copy = {...obs, occupancy: new Map(obs.occupancy)};
  for (const a of acts.filter(a => a.type === 'place')) {
    const size = sizeOf(obs, a.block);
    if (!size) continue;
    const b = {...a.target, name: a.block, size, rotation: a.rotation, planned: true, team: obs.team};
    for (const t of footprint(b, size)) copy.occupancy.set(key(t), b);
  }
  return copy;
}
export function perimeter(b) {
  const occupied = new Set(footprint(b, b.size).map(key)), result = new Map();
  for (const t of footprint(b, b.size)) for (const n of neighbors(t))
    if (!occupied.has(key(n))) result.set(key(n), n);
  return [...result.values()].sort(order);
}
export function nearestSite(obs, center, name, radius = 8) {
  const size = sizeOf(obs, name);
  if (!size) return null;
  const sites = [];
  for (let y = center.y - radius; y <= center.y + radius; y++)
    for (let x = center.x - radius; x <= center.x + radius; x++)
      if (fits(obs, {x, y}, size)) sites.push({x, y});
  return sites.sort((a, b) => distance(a, center) - distance(b, center) || order(a, b))[0] ?? null;
}
export function itemCount(obs, name) { return obs.coreItems[name] ?? null; }

/** Normalize only fresh, full layers. Unknown fields remain null, never fake zeroes.
 * Input: native Evaluation JSON or {summary, slice, catalog, context}.
 * context carries selected derived data, never authoritative native completion.
 */
export function observe(input) {
  if (!input || typeof input !== 'object') throw new Error('SNAPSHOT');
  if (input.kind === 'world-diff' || 'keyframe' in input || 'removed' in input)
    throw new Error('FULL_SNAPSHOT_REQUIRED');
  const s = input.summary ?? input, w = input.slice ?? input;
  if (input.summary && (s.version !== 'v0' || w.version !== 'v0' || !Number.isSafeInteger(w.stateVersion)))
    throw new Error('CONTRACT_VERSION_OR_UNSTAMPED_SLICE');
  const tick = s.stateVersion ?? input.tick;
  if (!Number.isSafeInteger(tick) || tick < 0 ||
      (w.stateVersion !== undefined && w.stateVersion !== tick)) throw new Error('STATE_VERSION');
  if (!Array.isArray(w.buildings) || !Array.isArray(w.plans ?? input.plans)) throw new Error('FULL_SNAPSHOT_REQUIRED');
  const catalog = input.catalog ?? {}, context = input.context ?? {};
  const buildings = w.buildings.map(r => {
    if (!Array.isArray(r) || r.length !== 16 || !Number.isSafeInteger(r[0]) || typeof r[1] !== 'string' || !r[1] ||
        !Number.isInteger(r[2]) || !Number.isInteger(r[3]) || !Number.isInteger(r[5]) || !Number.isFinite(r[6]) ||
        !Number.isInteger(r[7]) || r[7] < 0 || r[7] > 3 || !Number.isFinite(r[9]) || r[9] < 0 || r[9] > 1 ||
        !Array.isArray(r[10]) || r[10].some(v => !Number.isSafeInteger(v) || v < 0) ||
        !Array.isArray(r[12]) || !Array.isArray(r[14]) || !Array.isArray(r[15]) ||
        ![0, 6].includes(r[15].length) || !Number.isInteger(r[4]) || r[4] < 1 || r[4] > 32) throw new Error('BUILDING_ROW');
    return {id: r[0], name: r[1], x: r[2], y: r[3], size: r[4], team: r[5], health: r[6],
      rotation: r[7], progress: r[9], inventory: r[10], ammo: r[11], config: r[12],
      enabled: r[13], cargo: r[14], visual: r[15]};
  });
  const team = s.team ?? input.team;
  if (!Number.isInteger(team)) throw new Error('TEAM_REQUIRED');
  const plans = structuredClone(w.plans ?? input.plans), planTiles = new Set();
  for (const row of plans) {
    if (!Array.isArray(row) || row.length !== 4 || !row.every(Number.isSafeInteger) ||
        row[2] < (row[3] === -1 ? -1 : 0) || row[2] > 3)
      throw new Error('PLAN_ROW');
    const b = row[3] === -1 ? buildings.find(b => b.x === row[0] && b.y === row[1]) :
      catalog.contentBlocks?.find(b => b.id === row[3]);
    if (row[3] !== -1 && !b) throw new Error('PLAN_NATIVE_BLOCK_UNKNOWN');
    for (const p of footprint({x: row[0], y: row[1]}, b?.size ?? 1)) planTiles.add(key(p));
  }
  const occupancy = new Map();
  for (const b of buildings) for (const p of footprint(b, b.size)) {
    if (occupancy.has(key(p))) throw new Error('OVERLAPPING_BUILDINGS');
    occupancy.set(key(p), b);
  }
  let tiles = w.tiles;
  if (!tiles && input.map) {
    const {width, height, runs, palette} = input.map;
    if (!Number.isInteger(width) || !Number.isInteger(height) || width < 1 || height < 1 ||
        width * height > 1048576 || !Array.isArray(runs) || runs.length % 2) throw new Error('TERRAIN');
    tiles = [];
    for (let i = 0; i < runs.length; i += 2) {
      const count = runs[i], cell = palette?.[runs[i + 1]];
      if (!Number.isInteger(count) || count < 1 || tiles.length + count > width * height ||
          typeof cell !== 'string' || cell.split(':').length !== 3) throw new Error('TERRAIN');
      const [floor, overlay, staticBlock] = cell.split(':');
      for (let j = 0; j < count; j++) {
        const n = tiles.length;
        tiles.push({tile: {x: n % width, y: Math.floor(n / width)}, floor, overlay, staticBlock});
      }
    }
    if (tiles.length !== width * height) throw new Error('TERRAIN');
  }
  const ground = new Set(), blocked = new Set(), ores = new Map();
  for (const t of tiles ?? []) {
    if (!Number.isSafeInteger(t.tile?.x) || !Number.isSafeInteger(t.tile?.y) || typeof t.floor !== 'string' ||
        typeof t.overlay !== 'string' || typeof t.staticBlock !== 'string') throw new Error('TERRAIN_TILE');
    const k = key(t.tile);
    // Conservative floor policy: selected overrides must explicitly attest buildability.
    const floor = context.floors?.[t.floor];
    if (floor?.placeableOn === true && floor.deep !== true && floor.solid !== true ||
        !floor && !/water|tar|slag|cryofluid|space|empty/.test(t.floor)) ground.add(k);
    if (t.staticBlock !== 'air' && !context.clearedStaticTiles?.includes(k)) blocked.add(k);
    if (t.overlay?.startsWith('ore-')) {
      const item = t.overlay.slice(4);
      if (!ores.has(item)) ores.set(item, []);
      ores.get(item).push({...t.tile});
    }
  }
  for (const points of ores.values()) points.sort(order);
  const rawInventory = s.coreInventory ?? input.inventory;
  const coreItems = {};
  for (const [id, count] of Object.entries(rawInventory ?? {})) {
    const name = /^\d+$/.test(id) ? catalog.items?.[Number(id)] : id;
    if (name !== undefined) coreItems[name] = count;
  }
  const core = buildings.find(b => b.team === team && b.name.startsWith('core-')) ?? null;
  const units = (w.units ?? input.units ?? []).map(r => ({id: r[0], name: r[1], x: r[2], y: r[3],
    health: r[5], team: r[6], mineX: r[7], mineY: r[8]}));
  for (const u of units) if (!Number.isSafeInteger(u.id) || !Number.isFinite(u.x) || !Number.isFinite(u.y) ||
      !Number.isFinite(u.health) || !Number.isInteger(u.team) || !Number.isInteger(u.mineX) || !Number.isInteger(u.mineY))
    throw new Error('UNIT_ROW');
  if (new Set(units.map(u => u.id)).size !== units.length) throw new Error('DUPLICATE_UNITS');
  const controlled = s.controlled ?? input.controlled;
  const builder = units.find(u => u.id === controlled) ?? null;
  const maxHealth = context.maxHealth ?? {};
  return {stateVersion: tick, team, catalog, context, core, coreItems, buildings, units, builder,
    unitsComplete: Array.isArray(w.units ?? input.units) && (!input.summary || context.fullUnitLayer === true),
    builderKnown: controlled === -1 || controlled !== undefined && Array.isArray(w.units ?? input.units) &&
      (builder !== null || !input.summary || context.fullUnitLayer === true),
    occupancy, ground, blocked, ores, plans, planTiles,
    scope: JSON.stringify([team, w.region ?? null]),
    powerBalance: s.powerBalance ?? context.powerBalance ?? null,
    waveCountdown: context.waveCountdown ?? null,
    damaged: buildings.filter(b => b.team === team && Number.isFinite(maxHealth[b.name]) && b.health < maxHealth[b.name]),
    enemies: units.filter(u => u.team !== team && u.team !== 0),
    productionRates: s.productionRates ?? context.productionRates ?? null};
}

function integer(n) { if (!Number.isSafeInteger(n)) throw new Error('INTEGER_REQUIRED'); return n; }
function finite(n) { if (!Number.isFinite(n)) throw new Error('NUMBER_REQUIRED'); return n; }
function text(s) {
  // Bound both UTF-16/native and UTF-8 transport lengths conservatively.
  if (typeof s !== 'string' || s.length > 4096 || Buffer.byteLength(s) > 4096) throw new Error('TEXT_LIMIT');
  return s;
}
/** Local explicit lowering. Native IDs come ONLY from contentBlocks, never palette indices. */
export function lower(act, catalog) {
  if (act.type === 'open_panel') throw new Error('UNSUPPORTED_OPEN_PANEL');
  if (act.type === 'move') return ['move', finite(act.dx), finite(act.dy)];
  const x = integer(act.target?.x), y = integer(act.target?.y);
  switch (act.type) {
    case 'place': {
      const b = catalog.contentBlocks?.find(b => b.name === act.block && b.buildable === true);
      if (!b || !Number.isSafeInteger(b.id)) throw new Error('UNKNOWN_NATIVE_BLOCK');
      const r = integer(act.rotation);
      if (r < 0 || r > 3) throw new Error('ROTATION');
      return ['buildBlock', b.id, x, y, r];
    }
    case 'deconstruct': return ['breakBlock', x, y];
    case 'rotate': {
      if (act.rotation !== 1 && act.rotation !== -1) throw new Error('ROTATE_REQUIRES_SIGNED_STEP');
      return ['rotate', x, y, act.rotation];
    }
    case 'mine': return ['mine', x, y];
    case 'set_processor_code': return ['configureCode', x, y, text(act.code)];
    case 'configure': {
      const c = act.config;
      switch (c?.kind) {
        case 'scalar':
          if (!Number.isInteger(c.type) || c.type < 0 || c.type > 5) throw new Error('CONFIG_KIND');
          if (c.type === 1 && c.value !== 0 && c.value !== 1) throw new Error('CONFIG_BOOLEAN');
          return ['configure', x, y, c.type, integer(c.value)];
        case 'point': return ['configurePoint', x, y, integer(c.dx), integer(c.dy)];
        case 'text': return ['configureText', x, y, text(c.value)];
        case 'reset': return ['configureReset', x, y];
        case 'points': case 'bytes': {
          if (!Array.isArray(c.value) || c.value.length > 1024 || c.kind === 'points' && c.value.length % 2)
            throw new Error('CONFIG_ARRAY');
          const values = c.value.map(integer);
          if (c.kind === 'bytes' && values.some(v => v < 0 || v > 255)) throw new Error('CONFIG_BYTES');
          return [c.kind === 'points' ? 'configurePoints' : 'configureBytes', x, y, values];
        }
        default: throw new Error('CONFIG_KIND');
      }
    }
    default: throw new Error('UNSUPPORTED_ACTION');
  }
}
