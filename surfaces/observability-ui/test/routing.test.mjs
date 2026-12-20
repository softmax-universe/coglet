import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import { createPortPlan, routeEdge, placeEdgeLabel, createRoutingContext } from '../routing.mjs';

test('routes use distinct perimeter slots and only orthogonal finite segments', () => {
  const raw = createDemoSnapshot();
  raw.edges.push({ ...raw.edges[0], id: 'parallel' });
  const model = normalizeSnapshot(raw), plan = createPortPlan(model);
  const occupied = [];
  for (const edge of model.edges) {
    const route = routeEdge(model, edge, plan.get(edge.id));
    assert.ok(!route.d.includes('NaN'));
    route.points.forEach((p, i) => {
      assert.ok(Number.isFinite(p.x) && Number.isFinite(p.y));
      if (i) assert.ok(p.x === route.points[i - 1].x || p.y === route.points[i - 1].y, edge.id);
    });
    const box = placeEdgeLabel(model, edge, route.points, occupied);
    if (box) for (const prev of occupied.slice(0, -1)) {
      assert.ok(box.x + box.w <= prev.x || prev.x + prev.w <= box.x || box.y + box.h <= prev.y || prev.y + prev.h <= box.y);
    }
  }
  const first = raw.edges[0];
  assert.notDeepEqual(routeEdge(model, first, plan.get(first.id)).points[0], routeEdge(model, raw.edges.at(-1), plan.get('parallel')).points[0]);
});

test('runtime location kind is retained and moving an endpoint reroutes deterministically', () => {
  const raw = createDemoSnapshot();
  raw.root.kind = 'location';
  const model = normalizeSnapshot(raw), plan = createPortPlan(model), edge = model.edges[0];
  assert.equal(model.nodes.get(model.rootId).kind, 'location');
  const before = routeEdge(model, edge, plan.get(edge.id)).d;
  model.nodes.get(edge.source).x += 80;
  assert.notEqual(routeEdge(model, edge, plan.get(edge.id)).d, before);
  model.nodes.get(edge.source).x -= 80;
  assert.equal(routeEdge(model, edge, plan.get(edge.id)).d, before);
});

// ---- Hand-built geometry helpers -------------------------------------------------------------
// normalizeSnapshot leaves x/y/w/h at 0; layout normally fills them. Tests place cards explicitly.
const build = (children, edges) => normalizeSnapshot({ scope: 'test', root: { id: 'root', children }, edges });
const place = (model, id, x, y, w, h) => Object.assign(model.nodes.get(id), { x, y, w, h });
const HUGE = [-500, -500, 2000, 2000];
const obstacleIds = (ctx, model, edgeId) => {
  const byRect = new Map([...model.nodes.keys()].map(id => [ctx.rects.get(id), id]));
  return ctx.obstacles.get(edgeId).map(r => byRect.get(r)).sort();
};
const segments = points => points.slice(1).map((p, i) => [points[i], p]);
const crossesRect = ([a, b], r) => a.x === b.x
  ? a.x > r.x && a.x < r.x + r.w && Math.max(a.y, b.y) > r.y && Math.min(a.y, b.y) < r.y + r.h
  : a.y > r.y && a.y < r.y + r.h && Math.max(a.x, b.x) > r.x && Math.min(a.x, b.x) < r.x + r.w;

test('routeEdge falls back to A* detour around a wall that blocks every corridor candidate', () => {
  const model = build([{ id: 'a' }, { id: 'b' }, { id: 'wall' }], [{ id: 'e', source: 'a', target: 'b' }]);
  place(model, 'root', ...HUGE);
  place(model, 'a', 0, 0, 100, 60);
  place(model, 'b', 400, 0, 100, 60);
  place(model, 'wall', 200, -200, 40, 400);
  const edge = model.edges[0], plan = createPortPlan(model), ctx = createRoutingContext(model);
  const { points, d } = routeEdge(model, edge, plan.get('e'), ctx);

  // Ports sit on the facing sides at mid-height; the first/last points are the exact endpoints.
  assert.deepEqual(points[0], { x: 100, y: 30 });
  assert.deepEqual(points.at(-1), { x: 400, y: 30 });
  // The straight corridor would pass through the wall, so the route must leave y=30 and go around.
  assert.ok(points.some(p => p.y > 200 - 1 || p.y < -200 + 1), 'route should clear the wall vertically');
  const wall = model.nodes.get('wall');
  for (const seg of segments(points)) {
    assert.ok(seg[0].x === seg[1].x || seg[0].y === seg[1].y, 'segments stay orthogonal');
    assert.ok(!crossesRect(seg, wall), `segment ${JSON.stringify(seg)} must not cross the wall`);
  }
  assert.ok(!d.includes('NaN'));
  assert.ok(d.startsWith('M 100.0 30.0') && d.endsWith('L 400.0 30.0'));
  // Deterministic: identical inputs give identical output.
  assert.equal(routeEdge(model, edge, plan.get('e'), ctx).d, d);
});

test('routeEdge keeps the cheap corridor (no detour) when nothing blocks it', () => {
  const model = build([{ id: 'a' }, { id: 'b' }], [{ id: 'e', source: 'a', target: 'b' }]);
  place(model, 'root', ...HUGE);
  place(model, 'a', 0, 0, 100, 60);
  place(model, 'b', 400, 0, 100, 60);
  const plan = createPortPlan(model);
  const { points } = routeEdge(model, model.edges[0], plan.get('e'), createRoutingContext(model));
  assert.ok(points.every(p => p.y === 30), 'straight horizontal corridor expected');
  assert.deepEqual(points[0], { x: 100, y: 30 });
  assert.deepEqual(points.at(-1), { x: 400, y: 30 });
  assert.ok(points.every((p, i) => !i || p.x >= points[i - 1].x), 'monotonic left-to-right, no backtracking');
});

test('routeEdge degrades to an L-shaped fallback when the target port is unreachable', () => {
  const model = build([{ id: 'a' }, { id: 'b' }, { id: 'blocker' }], [{ id: 'e', source: 'a', target: 'b' }]);
  place(model, 'root', ...HUGE);
  place(model, 'a', 0, 0, 100, 60);
  place(model, 'b', 400, 0, 100, 60);
  // A user-dragged card swallowing b's outward port stub (386,30) makes A* unable to reach it.
  place(model, 'blocker', 300, -400, 90, 800);
  const plan = createPortPlan(model), ctx = createRoutingContext(model);
  const { points, d } = routeEdge(model, model.edges[0], plan.get('e'), ctx);

  // Fallback is [p, (q.x, p.y), q] wrapped by the real endpoints; it must still terminate.
  assert.deepEqual(points, [
    { x: 100, y: 30 }, { x: 114, y: 30 }, { x: 386, y: 30 }, { x: 386, y: 30 }, { x: 400, y: 30 },
  ]);
  assert.ok(points.every(p => Number.isFinite(p.x) && Number.isFinite(p.y)));
  assert.ok(!d.includes('NaN'));
  assert.equal(d, 'M 100.0 30.0 L 114.0 30.0 L 386.0 30.0 L 386.0 30.0 L 400.0 30.0');
});

test('createRoutingContext excludes ancestors and too-deep cards from edge obstacles', () => {
  const model = build([
    { id: 'A', children: [{ id: 'a1' }, { id: 'a2' }] },
    { id: 'b' },
    { id: 'deep', children: [{ id: 'd1', children: [{ id: 'd2' }] }] },
  ], [{ id: 'e', source: 'a1', target: 'b' }]);
  const ctx = createRoutingContext(model);
  const ids = obstacleIds(ctx, model, 'e');

  // Ancestors of either endpoint (A, root) never obstruct: they contain the whole corridor.
  assert.ok(!ids.includes('root'));
  assert.ok(!ids.includes('A'));
  // The endpoints themselves, their siblings and unrelated cards at depth <= max endpoint depth do.
  for (const id of ['a1', 'b', 'a2', 'deep', 'd1']) assert.ok(ids.includes(id), `${id} should obstruct`);
  // d2 (depth 3) is deeper than both endpoints (depths 2 and 1), so it is excluded.
  assert.ok(!ids.includes('d2'));
  assert.deepEqual(ids, ['a1', 'a2', 'b', 'd1', 'deep']);
});

test('createRoutingContext keeps an endpoint that is a descendant-free peer but drops one that owns the other endpoint', () => {
  // Edge from a container to its own child: the container is an ancestor of the target, so it must
  // not obstruct; the child endpoint still does.
  const model = build([{ id: 'box', children: [{ id: 'inner' }] }, { id: 'other' }], [{ id: 'e', source: 'box', target: 'inner' }]);
  const ids = obstacleIds(createRoutingContext(model), model, 'e');
  assert.ok(!ids.includes('box'), 'source that owns the target is not an obstacle');
  assert.ok(!ids.includes('root'));
  assert.ok(ids.includes('inner'));
  assert.ok(ids.includes('other'));
});

test('createRoutingContext.refresh tracks coordinates, collapsed card height and the label rail top', () => {
  const model = build([{ id: 'p', children: [{ id: 'k' }] }, { id: 'leaf' }], []);
  place(model, 'root', 0, 50, 1000, 1000);
  place(model, 'p', 20, 80, 300, 400);
  place(model, 'k', 30, 120, 50, 50);
  place(model, 'leaf', 400, 90, 100, 60);
  const ctx = createRoutingContext(model);
  assert.equal(ctx.top, 50 - 28);
  assert.deepEqual({ ...ctx.rects.get('p') }, { x: 20, y: 80, w: 300, h: 400 });
  const cardOf = id => ctx.cards[[...model.nodes.keys()].indexOf(id)];
  // Containers only expose their 38px header as an obstruction to labels; leaves keep full height.
  assert.equal(cardOf('p').h, 38);
  assert.equal(cardOf('root').h, 38);
  assert.equal(cardOf('leaf').h, 60);

  place(model, 'leaf', 410, 10, 100, 60);
  ctx.refresh(['leaf']);
  assert.deepEqual({ ...ctx.rects.get('leaf') }, { x: 410, y: 10, w: 100, h: 60 });
  assert.equal(ctx.top, 10 - 28);
});

test('placeEdgeLabel returns null for unlabeled edges and does not occupy space', () => {
  const model = build([{ id: 'a' }, { id: 'b' }], [{ id: 'e', source: 'a', target: 'b' }]);
  const occupied = [];
  assert.equal(placeEdgeLabel(model, model.edges[0], [{ x: 0, y: 0 }, { x: 500, y: 0 }], occupied), null);
  assert.equal(occupied.length, 0);
});

test('placeEdgeLabel places above the midpoint of a long free segment', () => {
  const model = build([{ id: 'a' }, { id: 'b' }], [{ id: 'e', source: 'a', target: 'b', label: 'hello' }]);
  place(model, 'root', 0, 0, 2000, 2000);
  place(model, 'a', 10, 500, 100, 60);
  place(model, 'b', 900, 500, 100, 60);
  const occupied = [];
  const box = placeEdgeLabel(model, model.edges[0], [{ x: 100, y: 300 }, { x: 700, y: 300 }], occupied);
  const w = Math.max(36, 5 * 6.4 + 12);
  assert.deepEqual(box, { x: 400 - w / 2, y: 300 - 18 - 5, w, h: 18 });
  assert.deepEqual(occupied, [box]);
});

test('placeEdgeLabel falls back to the above-card rail and slides right past occupied slots', () => {
  const model = build([{ id: 'a' }, { id: 'b' }], [{ id: 'e', source: 'a', target: 'b', label: 'x' }]);
  place(model, 'root', 0, 0, 1000, 1000);
  place(model, 'a', 10, 100, 100, 60);
  place(model, 'b', 300, 100, 100, 60);
  const ctx = createRoutingContext(model);
  const shortRoute = [{ x: 0, y: 0 }, { x: 5, y: 0 }]; // too short for any in-line label
  const occupied = [];

  const first = placeEdgeLabel(model, model.edges[0], shortRoute, occupied, ctx);
  assert.equal(ctx.top, -28);
  assert.deepEqual(first, { x: 0, y: ctx.top, w: 36, h: 18 });

  const second = placeEdgeLabel(model, model.edges[0], shortRoute, occupied, ctx);
  assert.deepEqual(second, { x: 36 + 12, y: ctx.top, w: 36, h: 18 });
  assert.deepEqual(occupied, [first, second]);
  // Rail labels never overlap each other.
  assert.ok(first.x + first.w <= second.x);
});

test('placeEdgeLabel rail skips slots overlapped by card headers', () => {
  const model = build([{ id: 'a' }, { id: 'b' }], [{ id: 'e', source: 'a', target: 'b', label: 'x' }]);
  place(model, 'root', 0, 0, 1000, 1000);
  // A header-sized card sitting in the rail band at x=0..100 forces the label to slide right.
  place(model, 'a', 0, -30, 100, 60);
  place(model, 'b', 500, 200, 100, 60);
  const ctx = createRoutingContext(model);
  assert.equal(ctx.top, -30 - 28);
  const box = placeEdgeLabel(model, model.edges[0], [{ x: 0, y: 0 }, { x: 5, y: 0 }], [], ctx);
  assert.equal(box.y, ctx.top);
  for (const c of ctx.cards) {
    assert.ok(box.x + box.w <= c.x || c.x + c.w <= box.x || box.y + box.h <= c.y || c.y + c.h <= box.y, 'rail label must be clear of cards');
  }
});
