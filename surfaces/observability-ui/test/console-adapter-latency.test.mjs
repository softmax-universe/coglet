import assert from 'node:assert/strict';
import test from 'node:test';
import { consoleToSnapshot } from '../console-adapter.mjs';
import { aggregateTelemetry, normalizeSnapshot } from '../model.mjs';

const D = 'bb'.repeat(32);
const C1 = `coglet:${'cc'.repeat(32)}`;
const C2 = `coglet:${'c2'.repeat(32)}`;
const NOW = 1_800_000_000;
const P50 = 'first_reply_latency_p50_ms';
const P95 = 'first_reply_latency_p95_ms';

const latency = (summary, capacity = 128) => ({ capacity, turns: [], rolling: { submit_to_first_reply_ms: summary } });
function modelOf(...latencies) {
  return normalizeSnapshot(consoleToSnapshot({
    version: 1, published_at: NOW, session: 'ee'.repeat(32), hub: 'aa'.repeat(32),
    targets: latencies.map((turn_latency, i) => ({
      coglet: [C1, C2][i], device: D, connected: true, events: [], turn_latency,
    })),
  }, { nowSec: NOW }));
}
const latencyOf = telemetry => telemetry.metrics.filter(m => m.key.includes('latency'));
const values = telemetry => Object.fromEntries(latencyOf(telemetry).map(m => [m.key, m.windows['1h'][0].v]));

test('first-reply p50 and p95 are ms samples whose labels name retained turns, not a time range', () => {
  const model = modelOf(latency({ count: 3, p50: 420, p95: 900 }));
  const { telemetry } = model.nodes.get(C1);
  assert.deepEqual(values(telemetry), { [P50]: 420, [P95]: 900 });
  for (const m of latencyOf(telemetry)) {
    assert.equal(m.unit, 'ms');
    assert.match(m.label, /last ≤128 turns, any time range/);
    assert.match(m.shortLabel, /turns/);
  }
  // No device or hub rollup of percentiles.
  for (const n of model.nodes.values()) if (n.kind !== 'coglet') assert.deepEqual(latencyOf(n.telemetry), []);
});

test('a measured zero is a value', () => {
  const { telemetry } = modelOf(latency({ count: 1, p50: 0, p95: 0 })).nodes.get(C1);
  assert.deepEqual(values(telemetry), { [P50]: 0, [P95]: 0 });
});

test('missing turn_latency, no samples and malformed values give no latency metric', () => {
  const bad = [
    undefined, null, 'x', {}, { rolling: null }, { turns: [], rolling: {} }, latency(null),
    latency({ count: 0, p50: null, p95: null }), latency({ count: 0, p50: 5, p95: 9 }),
    latency({ count: null, p50: 5, p95: 9 }), latency({ p50: 5, p95: 9 }),
    latency({ count: 2, p50: null, p95: null }), latency({ count: 2, p50: -1, p95: '9' }),
    latency({ count: 2, p50: Number.NaN, p95: Number.POSITIVE_INFINITY }),
  ];
  for (const turnLatency of bad) {
    const { telemetry } = modelOf(turnLatency).nodes.get(C1);
    assert.deepEqual(telemetry.metrics.map(m => m.key), ['tokens_per_min'], JSON.stringify(turnLatency));
  }
});

test('selecting two coglets shows the max of each percentile, not the sum', () => {
  const model = modelOf(latency({ count: 3, p50: 420, p95: 900 }), latency({ count: 9, p50: 100, p95: 1500 }));
  const telemetry = aggregateTelemetry([model.nodes.get(C1), model.nodes.get(C2)]);
  assert.deepEqual(values(telemetry), { [P50]: 420, [P95]: 1500 });
  for (const m of latencyOf(telemetry)) assert.match(m.label, /^Max .*turns/);
});
