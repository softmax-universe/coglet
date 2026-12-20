import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import {
  aggregateTelemetry,
  belongsTo,
  edgeMatchesSelection,
  normalizeSnapshot,
  safeHexColor,
} from '../model.mjs';

test('normalizeSnapshot computes arbitrary-depth dotted addresses and finite layout boxes', () => {
  const model = normalizeSnapshot(createDemoSnapshot());
  assert.equal(model.nodes.get('acme').address, 'Acme');
  assert.equal(model.nodes.get('alpha').address, 'Acme.Alpha');
  assert.equal(model.nodes.get('alpha.ctrl').address, 'Acme.Alpha.Control');
  assert.equal(model.nodes.get('alpha.exec').address, 'Acme.Alpha.Control.Executive');
  assert.equal(model.nodes.get('alpha.wd').address, 'Acme.Alpha.Control.Executive.Watchdog');
  assert.ok(model.worldW > 600 && model.worldH > 300);
  for (const n of model.nodes.values()) {
    assert.ok(Number.isFinite(n.x) && Number.isFinite(n.y) && n.w > 0 && n.h > 0, `bad box on ${n.id}`);
  }
});

test('normalizeSnapshot fails closed on missing scope, duplicate IDs, and dangling edges', () => {
  assert.throws(() => normalizeSnapshot(null), /object/);
  const noScope = createDemoSnapshot();
  noScope.scope = '   ';
  assert.throws(() => normalizeSnapshot(noScope), /scope/);

  const dup = createDemoSnapshot();
  dup.externals.push({ id: 'alpha.rcv', segment: 'Dup', label: 'Dup' });
  assert.throws(() => normalizeSnapshot(dup), /Duplicate node id/);

  const dangling = createDemoSnapshot();
  dangling.edges.push({ id: 'bad', source: 'alpha.rcv', target: 'nonexistent', stream: 'data' });
  assert.throws(() => normalizeSnapshot(dangling), /Dangling edge/);
});

test('single-select isolates IN/OUT wires and multi-select isolates strictly BETWEEN wires', () => {
  const model = normalizeSnapshot(createDemoSnapshot());
  assert.equal(belongsTo(model, 'alpha.rcv', 'alpha'), true);
  assert.equal(belongsTo(model, 'beta.rcv', 'alpha'), false);

  const e1 = model.edges.find(e => e.id === 'e1'); // ext.cli -> alpha.rcv
  const e6 = model.edges.find(e => e.id === 'e6'); // alpha.rcv -> alpha.run
  const e12 = model.edges.find(e => e.id === 'e12'); // beta.rcv -> beta.run

  // Single-select alpha.rcv: e1 (in) and e6 (out) match; unrelated e12 does not
  const single = new Set(['alpha.rcv']);
  assert.equal(edgeMatchesSelection(model, e1, single, 1.0), true);
  assert.equal(edgeMatchesSelection(model, e6, single, 1.0), true);
  assert.equal(edgeMatchesSelection(model, e12, single, 1.0), false);

  // Multi-select {alpha.rcv, alpha.run}: ONLY direct flow e6 between them matches
  const multi = new Set(['alpha.rcv', 'alpha.run']);
  assert.equal(edgeMatchesSelection(model, e6, multi, 1.0), true);
  assert.equal(edgeMatchesSelection(model, e1, multi, 1.0), false);
  assert.equal(edgeMatchesSelection(model, e12, multi, 1.0), false);
});

test('safeHexColor rejects non-hex CSS injection strings', () => {
  assert.equal(safeHexColor('#8b46ff'), '#8b46ff');
  assert.equal(safeHexColor('red; background:url(x)'), '#82dfb0');
  assert.equal(safeHexColor('javascript:alert(1)', '#67c6e8'), '#67c6e8');
});

test('aggregateTelemetry sums rates, takes max latency, and preserves null gaps', () => {
  const n1 = {
    telemetry: {
      metrics: [
        { key: 'runs_per_min', label: 'Runs', shortLabel: 'Runs', unit: 'runs/m', color: '#67c6e8', windows: { '1h': [{ t: 't0', v: 10 }, { t: 't1', v: null }] } },
        { key: 'latency_p95_ms', label: 'Latency', shortLabel: 'Lat', unit: 'ms', color: '#82dfb0', windows: { '1h': [{ t: 't0', v: 12 }, { t: 't1', v: 20 }] } },
      ],
      events: [{ ts: '10:00Z', ageMin: 5, kind: 'signal', type: 'a', source: 's1', summary: '', payload: '' }],
      logs: [{ ts: '10:00Z', ageMin: 5, level: 'INFO', source: 's1', msg: 'm1', fields: '' }],
    },
  };
  const n2 = {
    telemetry: {
      metrics: [
        { key: 'runs_per_min', label: 'Runs', shortLabel: 'Runs', unit: 'runs/m', color: '#67c6e8', windows: { '1h': [{ t: 't0', v: 4.5 }, { t: 't1', v: null }] } },
        { key: 'latency_p95_ms', label: 'Latency', shortLabel: 'Lat', unit: 'ms', color: '#82dfb0', windows: { '1h': [{ t: 't0', v: 30 }, { t: 't1', v: 15 }] } },
      ],
      events: [{ ts: '10:04Z', ageMin: 1, kind: 'patch', type: 'b', source: 's2', summary: '', payload: '' }],
      logs: [{ ts: '10:04Z', ageMin: 1, level: 'WARN', source: 's2', msg: 'm2', fields: '' }],
    },
  };
  const agg = aggregateTelemetry([n1, n2]);
  assert.deepEqual(agg.metrics.find(m => m.key === 'runs_per_min').windows['1h'], [
    { t: 't0', v: 14.5 },
    { t: 't1', v: null },
  ]);
  assert.deepEqual(agg.metrics.find(m => m.key === 'latency_p95_ms').windows['1h'], [
    { t: 't0', v: 30 },
    { t: 't1', v: 20 },
  ]);
  assert.equal(agg.events[0].type, 'b');
  assert.equal(agg.logs[0].level, 'WARN');
});

test('normalizes optional patches, memories, type and session metadata without authority defaults', () => {
  const raw = createDemoSnapshot();
  raw.root.children[0].telemetry = {};
  raw.root.cogletType = 'merge-queue';
  raw.root.sessions = [null, {}, { id: 's1', model: 'm', state: 'running', tokPerMin: 12, startedAt: 'now', secret: 'discard' }];
  raw.root.telemetry = { patches: [null, { id: 'p1', diff: '<script>diff</script>', author: 'host' }], memories: [] };
  const model = normalizeSnapshot(raw), node = model.nodes.get('acme');
  assert.equal(node.cogletType, 'merge-queue');
  assert.deepEqual(node.sessions, [{ id: 's1', model: 'm', state: 'running', tokPerMin: 12, startedAt: 'now' }]);
  assert.equal(node.telemetry.patches[0].diff, '<script>diff</script>');
  assert.deepEqual(node.telemetry.memories, []);
  assert.deepEqual(aggregateTelemetry([node]).memories, []);
  assert.equal(aggregateTelemetry([node, model.nodes.get('alpha')]).memories, undefined);
  assert.equal(model.nodes.get('alpha').telemetry.memories, undefined);
});
