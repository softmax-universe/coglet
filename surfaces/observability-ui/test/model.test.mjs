import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import {
  aggregateTelemetry,
  belongsTo,
  edgeMatchesSelection,
  fmtRate,
  normalizeMemories,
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

test('fmtRate formats each unit and renders non-finite or absent values as an em dash', () => {
  for (const bad of [null, undefined, NaN, Infinity, -Infinity]) assert.equal(fmtRate(bad, 'ms'), '—');
  assert.equal(fmtRate('12', 'ms'), '—'); // Number.isFinite does not coerce strings

  assert.equal(fmtRate(999, 'tok/m'), '999 tok/m');
  assert.equal(fmtRate(999.6, 'tok/m'), '1000 tok/m'); // rounds below the k threshold
  assert.equal(fmtRate(1000, 'tok/m'), '1.0k tok/m');
  assert.equal(fmtRate(12345, 'tok/m'), '12.3k tok/m');

  assert.equal(fmtRate(7, 'runs/m'), '7 runs/m');
  assert.equal(fmtRate(0, 'runs/m'), '0 runs/m');
  assert.equal(fmtRate(4.5, 'runs/m'), '4.5 runs/m');
  assert.equal(fmtRate(2.25, 'runs/m'), `${(2.25).toFixed(1)} runs/m`);

  assert.equal(fmtRate(12, 'ms'), '12.0 ms');
  assert.equal(fmtRate(0.04, 'ms'), '0.0 ms');

  assert.equal(fmtRate(5, 'req/s'), '5 req/s');
  assert.equal(fmtRate(5, ''), '5');
  assert.equal(fmtRate(5), '5');
  assert.equal(fmtRate(0), '0');
});

test('normalizeMemories distinguishes absent (undefined) from empty ([]) and sanitizes entries', () => {
  for (const absent of [undefined, null, 'x', 5, {}, { length: 0 }]) {
    assert.equal(normalizeMemories(absent), undefined);
  }
  assert.deepEqual(normalizeMemories([]), []);
  assert.deepEqual(normalizeMemories([null, 'str', 3, undefined]), []); // non-objects dropped, still present
  assert.deepEqual(
    normalizeMemories([{ id: 'm1', ts: 't', summary: 's', content: 'c', secret: 'drop' }, { id: 7, ts: null, content: {} }]),
    [
      { id: 'm1', ts: 't', summary: 's', content: 'c' },
      { id: '', ts: '', summary: '', content: '' },
    ],
  );
});

test('normalizeTelemetry (via normalizeSnapshot) sanitizes metrics, windows and finite values', () => {
  const raw = createDemoSnapshot();
  raw.root.telemetry = {
    metrics: [
      null,
      'str',
      { label: 'no key' },
      { key: 7 },
      {
        key: 'k1',
        color: 'red; background:url(x)',
        windows: {
          '5m': [
            { t: 'a', v: 1 },
            { t: 5, v: NaN },
            { t: 'c', v: Infinity },
            { t: 'd', v: -Infinity },
            { t: 'e', v: '3' },
            { t: 'f', v: null },
            { t: 'g' },
            null,
            { t: 'h', v: 0 },
          ],
          '1h': 'not-an-array',
          '24h': [],
          '99y': [{ t: 'x', v: 1 }],
        },
      },
      { key: 'k2', label: 'Label2', unit: 'ms', color: '#abc', windows: null },
      { key: 'k3', label: 'L3', shortLabel: 9, unit: 4, windows: 'bad' },
    ],
  };
  const t = normalizeSnapshot(raw).nodes.get('acme').telemetry;
  assert.deepEqual(t.metrics.map(m => m.key), ['k1', 'k2', 'k3']);

  const [k1, k2, k3] = t.metrics;
  assert.equal(k1.label, 'k1');
  assert.equal(k1.shortLabel, 'k1');
  assert.equal(k1.unit, '');
  assert.equal(k1.color, '#82dfb0'); // injection string falls back
  assert.deepEqual(Object.keys(k1.windows).sort(), ['24h', '5m']); // non-array and unknown ranges dropped
  assert.deepEqual(k1.windows['24h'], []); // empty window preserved
  assert.deepEqual(k1.windows['5m'], [
    { t: 'a', v: 1 },
    { t: '', v: null }, // NaN -> null, non-string t -> ''
    { t: 'c', v: null },
    { t: 'd', v: null },
    { t: 'e', v: null }, // numeric strings are not finite numbers
    { t: 'f', v: null },
    { t: 'g', v: null },
    { t: '', v: null }, // null point
    { t: 'h', v: 0 }, // zero is a real value, not a gap
  ]);

  assert.equal(k2.label, 'Label2');
  assert.equal(k2.shortLabel, 'Label2');
  assert.equal(k2.unit, 'ms');
  assert.equal(k2.color, '#abc');
  assert.deepEqual(k2.windows, {});

  assert.equal(k3.label, 'L3');
  assert.equal(k3.shortLabel, 'L3'); // non-string shortLabel falls back to label
  assert.equal(k3.unit, '');
  assert.deepEqual(k3.windows, {});
});

test('normalizeTelemetry (via normalizeSnapshot) defaults events/logs and tolerates malformed input', () => {
  const raw = createDemoSnapshot();
  raw.root.telemetry = null;
  raw.root.children[0].telemetry = {
    metrics: 'nope',
    events: [null, { ageMin: Infinity, kind: 1 }, { ts: 't', ageMin: 3, kind: 'patch', type: 'x', source: 's', summary: 'm', payload: 'p' }],
    logs: [7, { ageMin: NaN, level: null, msg: 5 }],
  };
  const model = normalizeSnapshot(raw);
  assert.deepEqual(model.nodes.get('acme').telemetry, { metrics: [], events: [], logs: [] });
  const t = model.nodes.get('alpha').telemetry;
  assert.deepEqual(t.metrics, []);
  assert.deepEqual(t.events, [
    { ts: '', ageMin: 0, kind: 'signal', type: 'event', source: '', summary: '', payload: '' },
    { ts: 't', ageMin: 3, kind: 'patch', type: 'x', source: 's', summary: 'm', payload: 'p' },
  ]);
  assert.deepEqual(t.logs, [{ ts: '', ageMin: 0, level: 'INFO', source: '', msg: '', fields: '' }]);
  assert.equal(t.patches, undefined);
  assert.equal(t.memories, undefined);
});
