/** Pure world-space routing: stable perimeter slots, Manhattan corridors and label packing. */
import { belongsTo } from './model.mjs';

const point = (x, y) => ({ x, y });
const overlaps = (a, b) => a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
const length = (a, b) => Math.abs(a.x - b.x) + Math.abs(a.y - b.y);

export function createPortPlan(model) {
  const groups = new Map(), plan = new Map();
  for (const edge of model.edges) {
    const a = model.nodes.get(edge.source), b = model.nodes.get(edge.target);
    const dx = b.x + b.w / 2 - a.x - a.w / 2, dy = b.y + b.h / 2 - a.y - a.h / 2;
    const horizontal = Math.abs(dx) >= Math.abs(dy);
    const sides = horizontal ? (dx >= 0 ? ['right', 'left'] : ['left', 'right']) : (dy >= 0 ? ['bottom', 'top'] : ['top', 'bottom']);
    const ports = [];
    [a, b].forEach((n, i) => {
      const key = `${n.id}:${sides[i]}`;
      if (!groups.has(key)) groups.set(key, []);
      const port = { node: n.id, side: sides[i], slot: 0, count: 0 };
      groups.get(key).push(port); ports.push(port);
    });
    plan.set(edge.id, ports);
  }
  for (const list of groups.values()) list.forEach((p, i) => { p.slot = i; p.count = list.length; });
  return plan;
}

function endpoint(model, port) {
  const n = model.nodes.get(port.node), f = (port.slot + 1) / (port.count + 1);
  const x = n.x + 10 + (n.w - 20) * f, y = n.y + 12 + (n.h - 24) * f;
  switch (port.side) {
    case 'left': return point(n.x, y);
    case 'right': return point(n.x + n.w, y);
    case 'top': return point(x, n.y);
    default: return point(x, n.y + n.h);
  }
}
const outward = (p, side, distance) => point(p.x + (side === 'left' ? -distance : side === 'right' ? distance : 0), p.y + (side === 'top' ? -distance : side === 'bottom' ? distance : 0));

function crosses(a, b, r) {
  return a.x === b.x ? a.x > r.x && a.x < r.x + r.w && Math.max(a.y, b.y) > r.y && Math.min(a.y, b.y) < r.y + r.h
    : a.y > r.y && a.y < r.y + r.h && Math.max(a.x, b.x) > r.x && Math.min(a.x, b.x) < r.x + r.w;
}

// A* on a rectilinear visibility grid. Only used when the cheap corridor candidates are blocked.
function detour(start, end, obstacles) {
  const xs = [...new Set([start.x, end.x, ...obstacles.flatMap(r => [r.x, r.x + r.w])])].sort((a, b) => a - b);
  const ys = [...new Set([start.y, end.y, ...obstacles.flatMap(r => [r.y, r.y + r.h])])].sort((a, b) => a - b);
  const width = xs.length, key = (x, y) => y * width + x;
  const s = key(xs.indexOf(start.x), ys.indexOf(start.y)), t = key(xs.indexOf(end.x), ys.indexOf(end.y));
  const open = new Set([s]), cost = new Map([[s, 0]]), prev = new Map();
  const at = k => point(xs[k % width], ys[Math.floor(k / width)]);
  while (open.size) {
    let cur, best = Infinity;
    for (const k of open) { const score = cost.get(k) + length(at(k), end); if (score < best) { best = score; cur = k; } }
    if (cur === t) {
      const route = [];
      for (let k = t; k !== undefined; k = prev.get(k)) route.push(at(k));
      return route.reverse();
    }
    open.delete(cur);
    const x = cur % width, y = Math.floor(cur / width), a = at(cur);
    for (const [nx, ny] of [[x - 1, y], [x + 1, y], [x, y - 1], [x, y + 1]]) {
      if (nx < 0 || nx >= width || ny < 0 || ny >= ys.length) continue;
      const k = key(nx, ny), b = at(k);
      if (obstacles.some(r => crosses(a, b, r))) continue;
      const next = cost.get(cur) + length(a, b);
      if (next >= (cost.get(k) ?? Infinity)) continue;
      cost.set(k, next); prev.set(k, cur); open.add(k);
    }
  }
  return [start, point(end.x, start.y), end]; // Overlapping user-dragged cards can make a port unreachable.
}

/**
 * Whether wires routed and labelled for `a` are right for `b`: the same cards in the same places and tree (drag
 * offsets included) and the same wires with their ends and labels, in the order that hands out ports and label places.
 */
export function sameRouting(a, b) {
  const near = (p, q) => Math.abs(p - q) < 1e-6; // a dragged place is a sum, added up in another order by an update
  return a.nodes.size === b.nodes.size && a.edges.length === b.edges.length
    && a.edges.every((e, i) => ['id', 'source', 'target', 'label'].every(k => e[k] === b.edges[i][k]))
    && [...b.nodes].every(([id, n]) => {
      const o = a.nodes.get(id);
      return !!o && o.depth === n.depth && a.parentMap.get(id) === b.parentMap.get(id)
        && ['x', 'y', 'w', 'h'].every(k => near(o[k], n[k]))
        && !(a.childrenMap.get(id) || []).length === !(b.childrenMap.get(id) || []).length;
    });
}

// Topology is immutable between snapshots. Cache ancestry tests and obstacle membership,
// while rectangle coordinates are refreshed once per animation frame.
export function createRoutingContext(model) {
  const rects = new Map([...model.nodes].map(([id]) => [id, { x: 0, y: 0, w: 0, h: 0 }]));
  const cards = new Map([...model.nodes].map(([id]) => [id, { x: 0, y: 0, w: 0, h: 0 }]));
  const obstacles = new Map();
  for (const e of model.edges) {
    obstacles.set(e.id, [...model.nodes.values()].filter(n => {
      if (n.id === e.source || n.id === e.target) return !(
        (n.id !== e.target && belongsTo(model, e.target, n.id)) ||
        (n.id !== e.source && belongsTo(model, e.source, n.id))
      );
      return !belongsTo(model, e.source, n.id) && !belongsTo(model, e.target, n.id) &&
        !belongsTo(model, n.id, e.source) && !belongsTo(model, n.id, e.target) &&
        n.depth <= Math.max(model.nodes.get(e.source).depth, model.nodes.get(e.target).depth);
    }).map(n => rects.get(n.id)));
  }
  const context = { rects, cards: [...cards.values()], obstacles, top: 0, hold(next) {
    model = next; // an update that `sameRouting` accepts: later moves are read from its cards
  }, refresh(ids = model.nodes.keys()) {
    for (const id of ids) {
      const n = model.nodes.get(id), r = rects.get(id), c = cards.get(id);
      Object.assign(r, { x: n.x, y: n.y, w: n.w, h: n.h });
      Object.assign(c, { x: n.x, y: n.y, w: n.w, h: (model.childrenMap.get(id) || []).length ? 38 : n.h });
    }
    context.top = Math.min(...[...model.nodes.values()].map(n => n.y)) - 28;
  } };
  context.refresh();
  return context;
}

export function routeEdge(model, edge, ports, context = createRoutingContext(model)) {
  const a = endpoint(model, ports[0]), b = endpoint(model, ports[1]);
  const p = outward(a, ports[0].side, 14 + ports[0].slot * 3), q = outward(b, ports[1].side, 14 + ports[1].slot * 3);
  const obstacles = context.obstacles.get(edge.id);
  const candidates = [
    [p, point(q.x, p.y), q], [p, point(p.x, q.y), q],
    [p, point((p.x + q.x) / 2, p.y), point((p.x + q.x) / 2, q.y), q],
    [p, point(p.x, (p.y + q.y) / 2), point(q.x, (p.y + q.y) / 2), q],
  ];
  const clear = candidates.filter(c => c.every((v, i) => !i || !obstacles.some(r => crosses(c[i - 1], v, r))));
  clear.sort((c, d) => c.reduce((s, v, i) => s + (i ? length(c[i - 1], v) : 0), 0) - d.reduce((s, v, i) => s + (i ? length(d[i - 1], v) : 0), 0));
  const points = [a, ...(clear[0] || detour(p, q, obstacles)), b];
  return { points, d: points.map((v, i) => `${i ? 'L' : 'M'} ${v.x.toFixed(1)} ${v.y.toFixed(1)}`).join(' ') };
}

export function placeEdgeLabel(model, edge, points, occupied, context = createRoutingContext(model)) {
  if (!edge.label) return null;
  const w = Math.max(36, [...edge.label].length * 6.4 + 12), h = 18;
  // Ancestor backgrounds contain the entire corridor; only their headers obstruct labels.
  const cards = context.cards;
  const free = r => !cards.some(c => overlaps(r, c)) && !occupied.some(c => overlaps(r, c));
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1], b = points[i];
    if (length(a, b) < w + 12) continue;
    for (const f of [0.5, 0.25, 0.75]) {
      const r = { x: a.x + (b.x - a.x) * f - w / 2, y: a.y + (b.y - a.y) * f - h - 5, w, h };
      if (free(r)) { occupied.push(r); return r; }
    }
  }
  // A dedicated above-card rail remains readable even for overlapping manual layouts.
  const y = context.top;
  let r = { x: 0, y, w, h };
  while (!free(r)) r = { ...r, x: r.x + w + 12 };
  occupied.push(r); return r;
}