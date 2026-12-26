import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import { TIME_RANGES, aggregateTelemetry, normalizeSnapshot } from '../model.mjs';

// Plain-object builders (no DOM, no normalizeSnapshot): aggregateTelemetry only reads node.telemetry.
const metric = (key, windows, label = `L-${key}`) => ({
  key, label, shortLabel: `S-${key}`, unit: 'u', color: '#67c6e8', windows,
});
const pts = (...vs) => vs.map((v, i) => ({ t: `t${i}`, v }));
const node = (telemetry) => ({ telemetry: { metrics: [], events: [], logs: [], ...telemetry } });
const ev = (ageMin, type) => ({ ts: '', ageMin, kind: 'signal', type, source: '', summary: '', payload: '' });
const lg = (ageMin, msg) => ({ ts: '', ageMin, level: 'INFO', source: '', msg, fields: '' });
const byKey = (agg, key) => agg.metrics.find(m => m.key === key);

test('aggregateTelemetry returns the very same telemetry object for a single selected node', () => {
  const n = node({ metrics: [metric('runs_per_min', { '1h': pts(1, 2) })], events: [ev(1, 'a')] });
  assert.equal(aggregateTelemetry([n]), n.telemetry); // identity (===), no copy, no label prefix
  assert.equal(aggregateTelemetry([n]).metrics[0].label, 'L-runs_per_min');
});

test('aggregateTelemetry caps events at 20 newest-first (ageMin ascending), dropping the oldest', () => {
  // 3 nodes x 15 events, ageMin 1..45 all distinct, interleaved across nodes.
  const nodes = [0, 1, 2].map(k => node({
    events: Array.from({ length: 15 }, (_, i) => ev(i * 3 + k + 1, `n${k}-${i}`)),
  }));
  const agg = aggregateTelemetry(nodes);
  assert.equal(agg.events.length, 20);
  const ages = agg.events.map(e => e.ageMin);
  assert.deepEqual(ages, Array.from({ length: 20 }, (_, i) => i + 1)); // 1..20, ascending
  // The 25 events beyond the cap are the oldest ones (ageMin 21..45); none survive.
  assert.ok(agg.events.every(e => e.ageMin <= 20));
  assert.equal(agg.events[0].type, 'n0-0');
  assert.equal(agg.events[1].type, 'n1-0');
  assert.equal(agg.events[2].type, 'n2-0');
});

test('aggregateTelemetry drops exactly the 10 oldest when 30 events are merged under the 20 cap', () => {
  const nodes = [0, 1].map(k => node({
    events: Array.from({ length: 15 }, (_, i) => ev(k * 100 + i, `n${k}-${i}`)),
  }));
  nodes.push(node({ events: [] }));
  const agg = aggregateTelemetry(nodes);
  assert.equal(agg.events.length, 20);
  assert.deepEqual(agg.events.slice(0, 15).map(e => e.type), Array.from({ length: 15 }, (_, i) => `n0-${i}`));
  assert.deepEqual(agg.events.slice(15).map(e => e.type), ['n1-0', 'n1-1', 'n1-2', 'n1-3', 'n1-4']);
});

test('aggregateTelemetry keeps input order for equal ageMin (stable sort)', () => {
  const a = node({ events: [ev(5, 'a1'), ev(5, 'a2')], logs: [lg(2, 'a1'), lg(2, 'a2')] });
  const b = node({ events: [ev(5, 'b1'), ev(1, 'b0')], logs: [lg(2, 'b1'), lg(0, 'b0')] });
  const agg = aggregateTelemetry([a, b]);
  assert.deepEqual(agg.events.map(e => e.type), ['b0', 'a1', 'a2', 'b1']);
  assert.deepEqual(agg.logs.map(l => l.msg), ['b0', 'a1', 'a2', 'b1']);
  assert.deepEqual(aggregateTelemetry([b, a]).events.map(e => e.type), ['b0', 'b1', 'a1', 'a2']);
});

test('aggregateTelemetry caps logs at 24 and keeps them newest-first', () => {
  const nodes = [0, 1, 2].map(k => node({
    logs: Array.from({ length: 12 }, (_, i) => lg(i * 3 + k, `n${k}-${i}`)),
  }));
  const agg = aggregateTelemetry(nodes);
  assert.equal(agg.logs.length, 24);
  assert.deepEqual(agg.logs.map(l => l.ageMin), Array.from({ length: 24 }, (_, i) => i));
  assert.equal(agg.logs[0].msg, 'n0-0');
  assert.ok(agg.logs.every(l => l.ageMin < 24));
  // Below the caps nothing is dropped.
  const small = aggregateTelemetry([node({ events: [ev(2, 'x')], logs: [lg(2, 'x')] }), node({})]);
  assert.equal(small.events.length, 1);
  assert.equal(small.logs.length, 1);
});

test('aggregateTelemetry takes from each node in turn where the cap falls among equal times', () => {
  const many = k => node({
    events: Array.from({ length: 20 }, (_, i) => ev(0, `n${k}-${i}`)),
    logs: Array.from({ length: 20 }, (_, i) => lg(0, `n${k}-${i}`)),
  });
  const agg = aggregateTelemetry([many(0), many(1)]);
  const names = (k, n) => Array.from({ length: n }, (_, i) => `n${k}-${i}`);
  // Half of each cap for each node, listed node by node as before.
  assert.deepEqual(agg.events.map(e => e.type), [...names(0, 10), ...names(1, 10)]);
  assert.deepEqual(agg.logs.map(l => l.msg), [...names(0, 12), ...names(1, 12)]);
});

test('aggregateTelemetry puts newer entries first and leaves the turns of a short list to the others', () => {
  const of = (name, ages) => node({ events: ages.map((age, i) => ev(age, `${name}${i}`)) });
  // 2 newer ones, then 18 places for the ties at age 3: `b` has only 4 of them.
  const agg = aggregateTelemetry([of('a', Array(30).fill(3)), of('b', [3, 3, 3, 3, 1, 1])]);
  assert.deepEqual(agg.events.map(e => e.type),
    ['b4', 'b5', ...Array.from({ length: 14 }, (_, i) => `a${i}`), 'b0', 'b1', 'b2', 'b3']);
  // Older entries get no place from a newer one, whichever node they are from.
  const newer = aggregateTelemetry([of('a', Array(20).fill(0)), of('b', Array(20).fill(1))]);
  assert.ok(newer.events.every(e => e.type.startsWith('a')));
});

test('aggregateTelemetry labels metrics Combined/Max by a case-insensitive latency|p95|p99 key match', () => {
  const keys = ['runs_per_min', 'latency_p95_ms', 'p99_x', 'LATENCY', 'Step_P95', 'tokens_per_min'];
  const mk = () => node({ metrics: keys.map(k => metric(k, { '5m': pts(1) }, `Label ${k}`)) });
  const agg = aggregateTelemetry([mk(), mk()]);
  assert.deepEqual(agg.metrics.map(m => m.key), keys); // first-seen order preserved
  assert.equal(byKey(agg, 'runs_per_min').label, 'Combined Label runs_per_min');
  assert.equal(byKey(agg, 'tokens_per_min').label, 'Combined Label tokens_per_min');
  assert.equal(byKey(agg, 'latency_p95_ms').label, 'Max Label latency_p95_ms');
  assert.equal(byKey(agg, 'p99_x').label, 'Max Label p99_x');
  assert.equal(byKey(agg, 'LATENCY').label, 'Max Label LATENCY');
  assert.equal(byKey(agg, 'Step_P95').label, 'Max Label Step_P95');
  // Other meta is carried over from the first node's metric.
  const m = byKey(agg, 'runs_per_min');
  assert.equal(m.shortLabel, 'S-runs_per_min');
  assert.equal(m.unit, 'u');
  assert.equal(m.color, '#67c6e8');
  // Max vs sum semantics follow the same regex.
  assert.equal(byKey(agg, 'runs_per_min').windows['5m'][0].v, 2);
  assert.equal(byKey(agg, 'LATENCY').windows['5m'][0].v, 1);
});

test('aggregateTelemetry truncates every window to the shortest series across nodes', () => {
  const a = node({ metrics: [metric('runs', { '1h': pts(1, 2, 3) })] });
  const b = node({ metrics: [metric('runs', { '1h': pts(10, 20) })] });
  const agg = aggregateTelemetry([a, b]);
  assert.deepEqual(byKey(agg, 'runs').windows['1h'], [{ t: 't0', v: 11 }, { t: 't1', v: 22 }]);
  // Order of nodes does not change the truncation length.
  assert.equal(byKey(aggregateTelemetry([b, a]), 'runs').windows['1h'].length, 2);
  // An empty series forces an empty aggregate window (present, not absent).
  const c = node({ metrics: [metric('runs', { '1h': [] })] });
  assert.deepEqual(byKey(aggregateTelemetry([a, c]), 'runs').windows['1h'], []);
});

test('aggregateTelemetry aggregates ranges present on only some nodes and omits ranges present on none', () => {
  const a = node({ metrics: [metric('runs', { '5m': pts(1, 2), '1h': pts(5, 6, 7) })] });
  const b = node({ metrics: [metric('runs', { '5m': pts(10, 20) })] });
  const agg = aggregateTelemetry([a, b]);
  const w = byKey(agg, 'runs').windows;
  assert.deepEqual(w['5m'], [{ t: 't0', v: 11 }, { t: 't1', v: 22 }]);
  assert.deepEqual(w['1h'], pts(5, 6, 7)); // only node A has it: its own series, full length
  for (const r of TIME_RANGES.filter(r => r !== '5m' && r !== '1h')) assert.equal(r in w, false, r);
  assert.deepEqual(Object.keys(w).sort(), ['1h', '5m']);
});

test('aggregateTelemetry ignores non-array window entries', () => {
  const a = node({ metrics: [metric('runs', { '1h': 'oops', '6h': null, '24h': pts(1, 2) })] });
  const b = node({ metrics: [metric('runs', { '1h': pts(3, 4), '6h': { length: 2 }, '24h': undefined })] });
  const w = byKey(aggregateTelemetry([a, b]), 'runs').windows;
  assert.deepEqual(w['1h'], pts(3, 4)); // string on A ignored
  assert.equal('6h' in w, false); // null / array-like object ignored on both
  assert.deepEqual(w['24h'], pts(1, 2)); // undefined on B ignored
  assert.equal('5m' in w, false);
});

test('aggregateTelemetry keeps a metric key present on only one node, equal to its own values', () => {
  const a = node({ metrics: [metric('runs', { '1h': pts(1, 2) }), metric('only_a', { '1h': pts(3, null, 5) }, 'Only A')] });
  const b = node({ metrics: [metric('runs', { '1h': pts(4, 5) }), metric('only_latency', { '1h': pts(9, 2) }, 'Only B')] });
  const agg = aggregateTelemetry([a, b]);
  assert.deepEqual(agg.metrics.map(m => m.key), ['runs', 'only_a', 'only_latency']);
  const onlyA = byKey(agg, 'only_a');
  assert.equal(onlyA.label, 'Combined Only A'); // prefix applies even with a single contributor
  assert.deepEqual(onlyA.windows['1h'], pts(3, null, 5));
  assert.equal(onlyA.shortLabel, 'S-only_a');
  const onlyB = byKey(agg, 'only_latency');
  assert.equal(onlyB.label, 'Max Only B');
  assert.deepEqual(onlyB.windows['1h'], pts(9, 2));
});

test('aggregateTelemetry rounds sums to 2 decimals, treats all-null points as null and takes t from the first series', () => {
  const a = node({ metrics: [metric('runs', { '1h': [{ t: 'A0', v: 0.1 }, { t: 'A1', v: null }, { t: 'A2', v: 1.005 }] })] });
  const b = node({ metrics: [metric('runs', { '1h': [{ t: 'B0', v: 0.2 }, { t: 'B1', v: null }, { t: 'B2', v: 2 }] })] });
  const w = byKey(aggregateTelemetry([a, b]), 'runs').windows['1h'];
  assert.equal(w[0].v, 0.3); // 0.1 + 0.2 = 0.30000000000000004 -> 0.3
  assert.equal(w[1].v, null); // all-null stays a gap, not 0
  assert.equal(w[2].v, +(3.005).toFixed(2));
  // Pinned current behavior: the window `t` label comes from the first series only.
  assert.deepEqual(w.map(p => p.t), ['A0', 'A1', 'A2']);
  assert.deepEqual(byKey(aggregateTelemetry([b, a]), 'runs').windows['1h'].map(p => p.t), ['B0', 'B1', 'B2']);
  // A null in one series is skipped, not treated as zero, for sum and max alike.
  const c = node({ metrics: [metric('latency_ms', { '1h': pts(null, 4) }), metric('runs', { '1h': pts(null, 4, null) })] });
  const d = node({ metrics: [metric('latency_ms', { '1h': pts(7, null) })] });
  assert.deepEqual(byKey(aggregateTelemetry([c, d]), 'latency_ms').windows['1h'].map(p => p.v), [7, 4]);
  assert.deepEqual(byKey(aggregateTelemetry([c, d]), 'runs').windows['1h'].map(p => p.v), [null, 4, null]);
  // Max over negative values stays negative (not clamped to 0).
  const e = node({ metrics: [metric('p99', { '1h': pts(-5) })] });
  const f = node({ metrics: [metric('p99', { '1h': pts(-2) })] });
  assert.equal(byKey(aggregateTelemetry([e, f]), 'p99').windows['1h'][0].v, -2);
});

test('aggregateTelemetry concatenates patches in selection order and keeps an absent history apart from an empty one', () => {
  const p = id => ({ id, ts: '', summary: '', author: '', status: '', diff: '' });
  const a = node({ patches: [p('a1'), p('a2')] });
  const none = node({}); // patches undefined
  const b = node({ patches: [p('b1')] });
  assert.deepEqual(aggregateTelemetry([a, none, b]).patches.map(x => x.id), ['a1', 'a2', 'b1']);
  assert.deepEqual(aggregateTelemetry([b, none, a]).patches.map(x => x.id), ['b1', 'a1', 'a2']);
  assert.equal(aggregateTelemetry([none, node({})]).patches, undefined);
  assert.equal(aggregateTelemetry([none, node({ patches: [] })]).patches, undefined);
  assert.equal(aggregateTelemetry([node({ patches: [] }), none]).patches, undefined);
  assert.deepEqual(aggregateTelemetry([node({ patches: [] }), node({ patches: [] })]).patches, []);
});

test('aggregateTelemetry concatenates memories only when every node supplies an array', () => {
  const m = id => ({ id, ts: '', summary: '', content: '' });
  const a = node({ memories: [m('a')] });
  const b = node({ memories: [m('b1'), m('b2')] });
  const empty = node({ memories: [] });
  const absent = node({});
  assert.deepEqual(aggregateTelemetry([a, b]).memories.map(x => x.id), ['a', 'b1', 'b2']);
  assert.deepEqual(aggregateTelemetry([a, empty, b]).memories.map(x => x.id), ['a', 'b1', 'b2']);
  assert.deepEqual(aggregateTelemetry([empty, empty]).memories, []);
  assert.equal(aggregateTelemetry([a, absent]).memories, undefined);
  assert.equal(aggregateTelemetry([absent, a, b]).memories, undefined);
  assert.equal(aggregateTelemetry([absent, absent]).memories, undefined);
});

test('aggregateTelemetry over two normalized demo coglet nodes yields one metric per distinct key with finite-or-null values', () => {
  const model = normalizeSnapshot(createDemoSnapshot());
  const nodes = [model.nodes.get('alpha'), model.nodes.get('beta')];
  assert.deepEqual(nodes.map(n => n.kind), ['coglet', 'coglet']);
  const agg = aggregateTelemetry(nodes);
  const distinct = new Set(nodes.flatMap(n => n.telemetry.metrics.map(m => m.key)));
  assert.ok(distinct.size >= 4);
  assert.equal(agg.metrics.length, distinct.size);
  assert.deepEqual(new Set(agg.metrics.map(m => m.key)), distinct);
  for (const m of agg.metrics) {
    assert.match(m.label, /^(Combined|Max) /);
    assert.deepEqual(Object.keys(m.windows).sort(), [...TIME_RANGES].sort());
    for (const r of TIME_RANGES) {
      assert.ok(m.windows[r].length > 0, `${m.key} ${r}`);
      for (const pt of m.windows[r]) {
        assert.ok(pt.v === null || Number.isFinite(pt.v), `${m.key} ${r} ${pt.v}`);
      }
    }
  }
  assert.match(byKey(agg, 'latency_p95_ms').label, /^Max /);
  assert.match(byKey(agg, 'runs_per_min').label, /^Combined /);
  // Demo sums: Combined runs/min at every point equals the per-node sum (2-decimal rounded).
  const [wa, wb] = nodes.map(n => n.telemetry.metrics.find(m => m.key === 'runs_per_min').windows['1h']);
  const sum = byKey(agg, 'runs_per_min').windows['1h'];
  sum.forEach((pt, i) => assert.equal(pt.v, +(wa[i].v + wb[i].v).toFixed(2)));
  // Events/logs: 3 per node merged, newest first; patches/memories concatenated across both nodes.
  assert.equal(agg.events.length, 6);
  assert.equal(agg.logs.length, 6);
  assert.deepEqual(agg.events.map(e => e.ageMin), [...agg.events.map(e => e.ageMin)].sort((x, y) => x - y));
  assert.equal(agg.patches.length, 2);
  assert.equal(agg.memories.length, 2);
});
