/**
 * Generic Cogent & Coglet Observability model:
 * fail-closed validation, recursive dotted addressing, flow-isolation predicates,
 * deterministic hierarchical auto-layout, and multi-select telemetry rollups.
 */

export const VALID_STREAMS = Object.freeze(['data', 'policy', 'patches', 'exceptions']);
export const TIME_RANGES = Object.freeze(['5m', '1h', '6h', '24h']);
export const STREAM_COLORS = Object.freeze({
  data: { stroke: 'var(--cyan)', pulse: 'var(--wire-pulse-data)', marker: 'cyan', labelInk: 'var(--wire-label-data)' },
  policy: { stroke: 'var(--amber)', pulse: 'var(--wire-pulse-policy)', marker: 'amber', labelInk: 'var(--wire-label-policy)' },
  patches: { stroke: 'var(--patch-purple)', pulse: 'var(--patch-purple-hi)', marker: 'patch', labelInk: 'var(--wire-label-patches)' },
  exceptions: { stroke: 'var(--exc-red)', pulse: 'var(--exc-red-hi)', marker: 'exception', labelInk: 'var(--wire-label-exceptions)' },
});

const HEX_COLOR = /^#[0-9a-fA-F]{3,8}$/;
const VALID_KINDS = new Set(['cogent', 'group', 'coglet', 'leaf', 'external', 'substrate', 'location']);

export function safeHexColor(color, fallback = '#82dfb0') {
  return typeof color === 'string' && HEX_COLOR.test(color) ? color : fallback;
}

export function fmtRate(v, unit) {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—';
  if (unit === 'tok/m') return v >= 1000 ? `${(v / 1000).toFixed(1)}k tok/m` : `${Math.round(v)} tok/m`;
  if (unit === 'runs/m') return `${v % 1 === 0 ? v : v.toFixed(1)} runs/m`;
  if (unit === 'ms') return `${v.toFixed(1)} ms`;
  if (unit === '%') return `${v.toFixed(1)}%`;
  if (unit === 'B') {
    const u = [['GiB', 1024 ** 3], ['MiB', 1024 ** 2], ['KiB', 1024]].find(([, d]) => v >= d);
    return u ? `${(v / u[1]).toFixed(1)} ${u[0]}` : `${Math.round(v)} B`;
  }
  return unit ? `${v} ${unit}` : String(v);
}

function assertFinite(n, label) {
  if (typeof n !== 'number' || !Number.isFinite(n)) throw new Error(`${label} must be finite`);
}

function normalizeIoContract(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const list = (arr, keys) => (Array.isArray(arr) ? arr.filter(x => x && typeof x === 'object').map(x => {
    const out = {};
    for (const k of keys) out[k] = typeof x[k] === 'string' ? x[k] : '';
    return out;
  }) : []);
  return {
    envelope: typeof raw.envelope === 'string' ? raw.envelope : '',
    requests: list(raw.requests, ['name', 'from', 'schema']),
    responses: list(raw.responses, ['name', 'to', 'schema']),
    alarms: list(raw.alarms, ['name', 'target', 'trigger', 'schema']),
  };
}

// Optional lists preserve absence (not authorized / not supplied) versus an empty result.
const text = value => typeof value === 'string' ? value : '';
export function normalizeMemories(raw) {
  return Array.isArray(raw) ? raw.filter(m => m && typeof m === 'object').map(m => ({
    id: text(m.id), ts: text(m.ts), summary: text(m.summary), content: text(m.content),
  })) : undefined;
}
function normalizePatches(raw) {
  return Array.isArray(raw) ? raw.filter(p => p && typeof p === 'object').map(p => ({
    id: text(p.id), ts: text(p.ts), summary: text(p.summary), author: text(p.author),
    status: text(p.status), diff: text(p.diff),
  })) : undefined;
}

function normalizeTelemetry(raw) {
  if (!raw || typeof raw !== 'object') return { metrics: [], events: [], logs: [] };
  const metrics = Array.isArray(raw.metrics) ? raw.metrics.filter(m => m && typeof m === 'object' && typeof m.key === 'string').map(m => {
    const windows = {};
    if (m.windows && typeof m.windows === 'object') {
      for (const r of TIME_RANGES) {
        if (Array.isArray(m.windows[r])) {
          windows[r] = m.windows[r].map(pt => ({
            t: typeof pt?.t === 'string' ? pt.t : '',
            v: pt?.v === null || pt?.v === undefined ? null : (Number.isFinite(pt.v) ? pt.v : null),
          }));
        }
      }
    }
    return {
      key: m.key,
      label: typeof m.label === 'string' ? m.label : m.key,
      shortLabel: typeof m.shortLabel === 'string' ? m.shortLabel : (m.label || m.key),
      unit: typeof m.unit === 'string' ? m.unit : '',
      color: safeHexColor(m.color),
      windows,
    };
  }) : [];
  const events = Array.isArray(raw.events) ? raw.events.filter(e => e && typeof e === 'object').map(e => ({
    ts: typeof e.ts === 'string' ? e.ts : '',
    ageMin: Number.isFinite(e.ageMin) ? e.ageMin : 0,
    kind: typeof e.kind === 'string' ? e.kind : 'signal',
    type: typeof e.type === 'string' ? e.type : 'event',
    source: typeof e.source === 'string' ? e.source : '',
    summary: typeof e.summary === 'string' ? e.summary : '',
    payload: typeof e.payload === 'string' ? e.payload : '',
  })) : [];
  const logs = Array.isArray(raw.logs) ? raw.logs.filter(l => l && typeof l === 'object').map(l => ({
    ts: typeof l.ts === 'string' ? l.ts : '',
    ageMin: Number.isFinite(l.ageMin) ? l.ageMin : 0,
    level: typeof l.level === 'string' ? l.level : 'INFO',
    source: typeof l.source === 'string' ? l.source : '',
    msg: typeof l.msg === 'string' ? l.msg : '',
    fields: typeof l.fields === 'string' ? l.fields : '',
  })) : [];
  return { metrics, events, logs, patches: normalizePatches(raw.patches), memories: normalizeMemories(raw.memories) };
}

/** Counters and gauges for the table; what a host does not report stays null. `at` is when they were read, in ms. */
function normalizeStats(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const out = { owner: text(raw.owner), code: text(raw.code) };
  for (const k of ['at', 'steps', 'failed', 'sent', 'busySeconds', 'waiting', 'tokensPerMin', 'rssBytes', 'pid',
    'cpuSeconds', 'tokensIn', 'tokensOut', 'costUsd', 'unpriced']) {
    out[k] = Number.isFinite(raw[k]) && raw[k] >= 0 ? raw[k] : null;
  }
  return out;
}

/** Validate, normalize, index, and lay out an ObservabilitySnapshot. */
export function normalizeSnapshot(raw) {
  if (!raw || typeof raw !== 'object') throw new Error('Snapshot must be an object');
  if (typeof raw.scope !== 'string' || !raw.scope.trim()) throw new Error('Snapshot requires non-empty scope');
  if (!raw.root || typeof raw.root !== 'object') throw new Error('Snapshot requires root node');

  const nodes = new Map();
  const childrenMap = new Map();
  const parentMap = new Map();
  const visiting = new Set();

  function walkNode(n, parentId, parentAddr, depth, fallbackKind) {
    if (!n || typeof n !== 'object') throw new Error('Node must be an object');
    if (typeof n.id !== 'string' || !n.id.trim()) throw new Error('Node requires non-empty string id');
    if (visiting.has(n.id)) throw new Error(`Cycle detected at node ${n.id}`);
    if (nodes.has(n.id)) throw new Error(`Duplicate node id: ${n.id}`);
    visiting.add(n.id);

    const kind = VALID_KINDS.has(n.kind) ? n.kind : fallbackKind;
    const label = typeof n.label === 'string' && n.label.trim() ? n.label.trim() : n.id;
    const segment = typeof n.segment === 'string' && n.segment.trim() ? n.segment.trim() : label.replace(/\s+/g, '');
    const address = parentAddr ? `${parentAddr}.${segment}` : segment;
    const load = n.load && typeof n.load === 'object' ? {
      tokensPerMin: Number.isFinite(n.load.tokensPerMin) ? n.load.tokensPerMin : null,
      runsPerMin: Number.isFinite(n.load.runsPerMin) ? n.load.runsPerMin : null,
      maxTokens: Number.isFinite(n.load.maxTokens) && n.load.maxTokens > 0 ? n.load.maxTokens : 35000,
      maxRuns: Number.isFinite(n.load.maxRuns) && n.load.maxRuns > 0 ? n.load.maxRuns : 60,
    } : null;

    const record = {
      id: n.id, kind, label, segment, address, depth, parentId,
      status: typeof n.status === 'string' ? n.status : 'unknown',
      subtitle: typeof n.subtitle === 'string' ? n.subtitle : '',
      description: typeof n.description === 'string' ? n.description : '',
      note: typeof n.note === 'string' ? n.note : null,
      // What it is for: null where the host knows no roles, empty if nobody stated it.
      role: typeof n.role === 'string' ? n.role.trim() : null,
      // What else the host knows of it, by name: a text or a list of texts.
      fields: n.fields && typeof n.fields === 'object' ? { ...n.fields } : {},
      load,
      stats: normalizeStats(n.stats),
      cogletType: text(n.cogletType),
      sessions: Array.isArray(n.sessions) ? n.sessions.filter(s => s && typeof s.id === 'string').map(s => ({
        id: s.id, model: text(s.model), state: text(s.state), startedAt: text(s.startedAt),
        tokPerMin: Number.isFinite(s.tokPerMin) ? s.tokPerMin : null,
      })) : [],
      ioContract: normalizeIoContract(n.ioContract),
      telemetry: normalizeTelemetry(n.telemetry),
      x: 0, y: 0, w: 0, h: 0,
    };
    nodes.set(n.id, record);
    parentMap.set(n.id, parentId);
    const kids = [];
    if (Array.isArray(n.children)) {
      for (const ch of n.children) {
        kids.push(walkNode(ch, n.id, address, depth + 1, depth === 0 ? 'coglet' : depth === 1 ? 'group' : 'coglet').id);
      }
    }
    childrenMap.set(n.id, kids);
    visiting.delete(n.id);
    return record;
  }

  const root = walkNode(raw.root, null, '', 0, 'cogent');
  const externals = (Array.isArray(raw.externals) ? raw.externals : []).map(n => walkNode(n, null, 'External', 1, 'external'));
  const substrates = (Array.isArray(raw.substrates) ? raw.substrates : []).map(n => walkNode(n, null, 'Substrate', 1, 'substrate'));

  const edges = [];
  const edgeIds = new Set();
  for (const e of (Array.isArray(raw.edges) ? raw.edges : [])) {
    if (!e || typeof e !== 'object') throw new Error('Edge must be an object');
    const id = typeof e.id === 'string' && e.id ? e.id : `edge-${edges.length}`;
    if (edgeIds.has(id)) throw new Error(`Duplicate edge id: ${id}`);
    edgeIds.add(id);
    if (!nodes.has(e.source) || !nodes.has(e.target)) throw new Error(`Dangling edge endpoint on ${id}`);
    const stream = VALID_STREAMS.includes(e.stream) ? e.stream : 'data';
    const srcNode = nodes.get(e.source);
    const dstNode = nodes.get(e.target);
    const inferredTier = Math.max(srcNode.depth, dstNode.depth) >= 4 ? 2
      : Math.max(srcNode.depth, dstNode.depth) >= 2 ? 1 : 0;
    const tier = Number.isInteger(e.tier) && e.tier >= 0 && e.tier <= 2 ? e.tier : inferredTier;
    if (e.weight !== undefined) assertFinite(e.weight, `edge ${id} weight`);
    edges.push({
      id, source: e.source, target: e.target, stream,
      label: typeof e.label === 'string' ? e.label : '',
      active: Boolean(e.active), tier,
    });
  }

  const layout = computeLayout(root, externals, substrates, nodes, childrenMap);
  return {
    scope: raw.scope.trim(),
    brand: typeof raw.brand === 'string' && raw.brand.trim() ? raw.brand.trim() : root.label,
    live: raw.live !== false,
    rootId: root.id,
    externals: externals.map(n => n.id),
    substrates: substrates.map(n => n.id),
    nodes, childrenMap, parentMap, edges,
    worldW: layout.worldW, worldH: layout.worldH,
  };
}

/** Deterministic hierarchical auto-layout for arbitrary-depth Cogent trees. */
function computeLayout(root, externals, substrates, nodes, childrenMap) {
  const LEAF_W = 248, LEAF_H = 96, SUB_W = 114, SUB_H = 34, PAD = 44, GAP = 88, HDR = 48;

  // Columns of the cards inside a node. A group of more than 25 gets about as many as rows, so that it is
  // about as wide in proportion as a window and a large one does not become a tall strip.
  function columns(n, count) {
    if (n.depth === 0) return Math.min(3, Math.max(1, Math.ceil(Math.sqrt(count))));
    return n.kind === 'group' ? Math.min(count, Math.max(5, Math.ceil(Math.sqrt(count)))) : 1;
  }

  function measure(id) {
    const n = nodes.get(id);
    const kids = childrenMap.get(id) || [];
    if (!kids.length) {
      n.w = n.depth >= 4 ? SUB_W : LEAF_W;
      n.h = n.depth >= 4 ? SUB_H : LEAF_H;
      return;
    }
    // Coglet with internal leaf subparts fits inside a compact card (cross-fades at LOD2)
    const allLeaves = kids.every(k => (childrenMap.get(k) || []).length === 0);
    if (n.kind === 'coglet' && n.depth >= 3 && allLeaves) {
      const cols = Math.min(3, Math.max(1, Math.ceil(Math.sqrt(kids.length))));
      const rows = Math.ceil(kids.length / cols);
      n.w = Math.max(LEAF_W, cols * SUB_W + (cols - 1) * 28 + 20);
      n.h = Math.max(LEAF_H, HDR + rows * SUB_H + (rows - 1) * 28 + 14);
      n._lod2Container = true;
      return;
    }
    for (const k of kids) measure(k);
    const cols = columns(n, kids.length);
    let totalH = HDR + PAD, maxRowW = 0;
    for (let i = 0; i < kids.length; i += cols) {
      const row = kids.slice(i, i + cols);
      const rowW = row.reduce((s, k) => s + nodes.get(k).w, 0) + (row.length - 1) * GAP;
      const rowH = Math.max(...row.map(k => nodes.get(k).h));
      maxRowW = Math.max(maxRowW, rowW);
      totalH += rowH + (i + cols < kids.length ? GAP : 0);
    }
    n.w = Math.max(LEAF_W + PAD * 2, maxRowW + PAD * 2);
    n.h = totalH + PAD;
  }

  function place(id, x, y) {
    const n = nodes.get(id);
    n.x = x; n.y = y;
    const kids = childrenMap.get(id) || [];
    if (!kids.length) return;
    if (n._lod2Container) {
      const cols = Math.min(3, Math.max(1, Math.ceil(Math.sqrt(kids.length))));
      const cellW = (n.w - 20 - (cols - 1) * 28) / cols;
      const rows = Math.ceil(kids.length / cols);
      const cellH = (n.h - HDR - 16 - (rows - 1) * 28) / rows;
      kids.forEach((k, idx) => {
        const kn = nodes.get(k);
        kn.w = cellW; kn.h = cellH;
        kn.x = x + 10 + (idx % cols) * (cellW + 28);
        kn.y = y + HDR + 4 + Math.floor(idx / cols) * (cellH + 28);
      });
      return;
    }
    const cols = columns(n, kids.length);
    let cy = y + HDR + PAD / 2;
    for (let i = 0; i < kids.length; i += cols) {
      const row = kids.slice(i, i + cols);
      const rowW = row.reduce((s, k) => s + nodes.get(k).w, 0) + (row.length - 1) * GAP;
      const rowH = Math.max(...row.map(k => nodes.get(k).h));
      let cx = x + (n.w - rowW) / 2;
      for (const k of row) {
        place(k, cx, cy);
        cx += nodes.get(k).w + GAP;
      }
      cy += rowH + GAP;
    }
  }

  measure(root.id);
  const SIDE_W = 240, SIDE_H = 88, SIDE_GAP = 76, MARGIN = 80, COL_GAP = 240;
  const hasExt = externals.length > 0;
  const hasSub = substrates.length > 0;
  const rootX = MARGIN + (hasExt ? SIDE_W + COL_GAP : 0);
  const sideTotalH = Math.max(externals.length, substrates.length) * (SIDE_H + SIDE_GAP);
  const worldH = Math.max(root.h, sideTotalH) + MARGIN * 2;
  const rootY = (worldH - root.h) / 2;
  place(root.id, rootX, rootY);

  const placeColumn = (list, colX) => {
    const colH = list.length * SIDE_H + Math.max(0, list.length - 1) * SIDE_GAP;
    let cy = (worldH - colH) / 2;
    for (const n of list) { n.x = colX; n.y = cy; n.w = SIDE_W; n.h = SIDE_H; cy += SIDE_H + SIDE_GAP; }
  };
  if (hasExt) placeColumn(externals, MARGIN);
  if (hasSub) placeColumn(substrates, rootX + root.w + COL_GAP);

  const worldW = rootX + root.w + (hasSub ? COL_GAP + SIDE_W : 0) + MARGIN;
  return { worldW, worldH };
}

export const isBroken = (status) => status === 'error' || status === 'degraded' || status === 'faulted';

/** By id, how many nodes below a node report that they failed. A node with none is not listed. */
export function failedInside(model) {
  const counts = new Map();
  for (const n of model.nodes.values()) {
    if (!isBroken(n.status)) continue;
    for (let up = model.parentMap.get(n.id); up; up = model.parentMap.get(up)) counts.set(up, (counts.get(up) || 0) + 1);
  }
  return counts;
}

const FAILED_SHOWN = 8;
/** The nodes below a node that report that they failed, in the order of the tree: the first ones and how many there are. */
export function failedBelow(model, id) {
  const all = [];
  const walk = parent => (model.childrenMap?.get(parent) || []).forEach((kid) => {
    const n = model.nodes.get(kid);
    if (isBroken(n.status)) all.push({ id: kid, address: n.address, status: n.status, reason: n.note || n.subtitle || '' });
    walk(kid);
  });
  walk(id);
  return { shown: all.slice(0, FAILED_SHOWN), total: all.length };
}

export function belongsTo(model, endpointId, ancestorId) {
  let cur = endpointId;
  while (cur) {
    if (cur === ancestorId) return true;
    cur = model.parentMap.get(cur) || null;
  }
  return false;
}

export function deepestSelectedOwner(model, endpointId, selectedIds) {
  let cur = endpointId;
  while (cur) {
    if (selectedIds.has(cur)) return cur;
    cur = model.parentMap?.get(cur) || null; // a model without the map has no node inside another
  }
  return null;
}

/** True iff edge should be visible given current selection set. */
export function edgeMatchesSelection(model, edge, selectedIds, zoom = 1) {
  if (selectedIds.size === 0) return true;
  if (selectedIds.size === 1) {
    const [sel] = selectedIds;
    const sIn = belongsTo(model, edge.source, sel);
    const dIn = belongsTo(model, edge.target, sel);
    if (sIn !== dIn) return true;
    return sIn && dIn && zoom >= 1.8 && model.nodes.get(sel)?.kind === 'coglet';
  }
  const oSrc = deepestSelectedOwner(model, edge.source, selectedIds);
  const oDst = deepestSelectedOwner(model, edge.target, selectedIds);
  return oSrc !== null && oDst !== null && oSrc !== oDst;
}

/**
 * The newest `cap` entries of several lists, in order of age and, at the same age, of the lists. Where the cap
 * falls among entries of the same age, it takes one from each list in turn, so no list uses it up.
 */
function newestOfEach(lists, cap) {
  const all = lists.flatMap((list) => {
    const seen = new Map(); // how many entries of this age the list had before
    return list.map((item) => {
      const turn = seen.get(item.ageMin) ?? 0;
      seen.set(item.ageMin, turn + 1);
      return { item, turn };
    });
  }).sort((a, b) => a.item.ageMin - b.item.ageMin); // stable: the lists stay in their order
  const kept = new Set([...all].sort((a, b) => a.item.ageMin - b.item.ageMin || a.turn - b.turn).slice(0, cap));
  return all.filter(e => kept.has(e)).map(e => e.item);
}

/** Combine standard { metrics, events, logs } across multi-selected nodes. */
export function aggregateTelemetry(selectedNodes) {
  if (selectedNodes.length === 1) return selectedNodes[0].telemetry;
  const byKey = new Map();
  for (const n of selectedNodes) {
    for (const m of n.telemetry.metrics) {
      if (!byKey.has(m.key)) byKey.set(m.key, { meta: m, list: [] });
      byKey.get(m.key).list.push(m);
    }
  }
  const metrics = [];
  for (const [key, { meta, list }] of byKey) {
    const isMax = /latency|p95|p99/i.test(key);
    const windows = {};
    for (const r of TIME_RANGES) {
      const series = list.map(m => m.windows[r]).filter(Array.isArray);
      if (!series.length) continue;
      const len = Math.min(...series.map(s => s.length));
      windows[r] = Array.from({ length: len }, (_, i) => {
        const vals = series.map(s => s[i]?.v).filter(v => v !== null && v !== undefined);
        const v = !vals.length ? null : isMax ? Math.max(...vals) : +(vals.reduce((a, b) => a + b, 0)).toFixed(2);
        return { t: series[0][i]?.t || '', v };
      });
    }
    metrics.push({ ...meta, label: `${isMax ? 'Max' : 'Combined'} ${meta.label}`, windows });
  }
  // An absent patch history stays absent unless another selected node gave patches to list.
  const patches = selectedNodes.flatMap(n => n.telemetry.patches || []);
  const events = newestOfEach(selectedNodes.map(n => n.telemetry.events), 20);
  const logs = newestOfEach(selectedNodes.map(n => n.telemetry.logs), 24);
  return { metrics, events, logs,
    patches: patches.length || selectedNodes.every(n => n.telemetry.patches !== undefined) ? patches : undefined,
    memories: selectedNodes.every(n => n.telemetry.memories !== undefined)
      ? selectedNodes.flatMap(n => n.telemetry.memories) : undefined,
  };
}

/**
 * The wires with one end in the selection, by the node at the other end. An end is in the selection if it is
 * a selected node or lies inside one, as on the map. Each peer has one entry for each stream and label, which
 * says whether the selection sends to the peer on it, receives from it, or both.
 */
export function peerWires(model, selectedIds) {
  const peers = new Map();
  for (const e of model.edges) {
    const sends = deepestSelectedOwner(model, e.source, selectedIds) !== null;
    if (sends === (deepestSelectedOwner(model, e.target, selectedIds) !== null)) continue;
    const id = sends ? e.target : e.source;
    if (!peers.has(id)) peers.set(id, new Map());
    const wires = peers.get(id), key = JSON.stringify([e.stream, e.label]);
    if (!wires.has(key)) wires.set(key, { stream: e.stream, label: e.label, to: false, from: false });
    wires.get(key)[sends ? 'to' : 'from'] = true;
  }
  return peers;
}

/** The wires between several selected nodes: those the map shows for such a selection, in the order of the model. */
export function wiresBetween(model, selectedIds) {
  return selectedIds.size < 2 ? [] : model.edges.filter(e => edgeMatchesSelection(model, e, selectedIds));
}

// What the map draws from the model.

const statusDotColor = (s) => ({
  healthy: 'var(--mint)', running: 'var(--mint)', attention: 'var(--amber)', paused: 'var(--amber)',
  error: 'var(--exc-red)', degraded: 'var(--exc-red)', faulted: 'var(--exc-red)', idle: 'var(--cyan)',
}[s] || 'var(--muted)');
export const needsAttention = (s) => s === 'attention' || s === 'paused';
// Stopped is a hollow ring so it differs from unknown by shape, not only colour.
export const statusDotPaint = (s) => (s === 'stopped'
  ? { fill: 'none', stroke: 'var(--muted)', 'stroke-width': 1.4 }
  : { fill: statusDotColor(s) });

/**
 * Everything the map is drawn from, as one string: cards with their places before any drag, wires and card
 * badges. Stats and telemetry are not on the map. Null if it cannot be told, so that the map is drawn.
 */
export function drawnKey(m, cardBadges) {
  try {
    return JSON.stringify([m.rootId, m.externals, m.substrates, m.worldW, m.worldH,
      [...m.nodes.values()].map(n => [n.id, n.parentId, n.kind, n.depth, n.label, n.segment, n.address, n.status,
        n.subtitle, n.load, n.x, n.y, n.w, n.h, !!n._lod2Container, cardBadges?.(n)]),
      m.edges.map(e => [e.id, e.source, e.target, e.stream, e.label, e.active, e.tier])],
    (k, v) => (typeof v === 'number' && !Number.isFinite(v) ? `${v}` : v)); // not the same as null on a badge
  } catch { return null; }
}

/** The cards a selection rectangle (in world units) takes: those drawn at this zoom, without the ones around another hit. */
export function marqueeHits(model, { x0, y0, x1, y1 }, t1, t2) {
  const hits = [];
  for (const n of model.nodes.values()) {
    if (n.depth === 0) continue;
    if (t2 <= 0.05 && model.nodes.get(n.parentId)?._lod2Container) continue; // a part of a compact card
    if (n.depth >= 2 && n.kind !== 'external' && n.kind !== 'substrate' && t1 <= 0.05) continue;
    if (n.x <= x1 && n.x + n.w >= x0 && n.y <= y1 && n.y + n.h >= y0) hits.push(n.id);
  }
  return new Set(hits.filter(id => !hits.some(other => other !== id && belongsTo(model, other, id))));
}
