import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import { createPortPlan, routeEdge, placeEdgeLabel } from '../routing.mjs';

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
