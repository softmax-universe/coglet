import assert from 'node:assert/strict';
import test from 'node:test';
import { consoleToSnapshot, fmtBytes, fmtPct } from '../console-adapter.mjs';
import { fmtRate, normalizeSnapshot } from '../model.mjs';
import { Rates, rowsOf, tellingColumns } from '../rows.mjs';

const H = 'aa'.repeat(32);
const D = 'bb'.repeat(32);
const C1 = `coglet:${'cc'.repeat(32)}`;
const C2 = `coglet:${'c2'.repeat(32)}`;
const NOW = 1_800_000_000;

function fixture() {
  return {
    version: 1, published_at: NOW, session: 'ee'.repeat(32), hub: H,
    process: { cpu_pct: 12.5, rss_bytes: 150 * 1024 * 1024 },
    presence: null,
    targets: [
      { coglet: C1, device: D, connected: true, status: { state: 'running', step: '7', pending: 0 },
        events: [{ source: `surface:${'dd'.repeat(32)}`, target: C1, seq: '3', kind: 'sensor.tick', correlation_id: '11'.repeat(16) }],
        turn_latency: { turns: [], rolling: {} }, usage: { tokens_per_min: 1200 } },
      { coglet: C2, device: D, connected: true, status: null, events: [], usage: { tokens_per_min: 300 } },
    ],
  };
}
const at = (raw, nowSec = NOW) => consoleToSnapshot(raw, { nowSec });

test('maps live export to a snapshot the UI model accepts, with rolled-up tok/m, CPU and RSS', () => {
  const snap = at(fixture());
  const model = normalizeSnapshot(snap);
  const hub = model.nodes.get(`hub:${H}`);
  assert.equal(hub.load.tokensPerMin, 1500);
  assert.match(hub.subtitle, /1500 tok\/m · CPU 12\.5% · RSS 150\.0 MiB/);
  const keys = hub.telemetry.metrics.map(m => m.key);
  assert.deepEqual(keys, ['tokens_per_min', 'cpu_pct', 'rss_bytes']);
  assert.equal(hub.telemetry.metrics[1].windows['5m'][0].v, 12.5);
  const c1 = model.nodes.get(C1);
  assert.equal(c1.load.tokensPerMin, 1200);
  assert.equal(c1.status, 'healthy');
  assert.equal(c1.telemetry.events[0].type, 'sensor.tick');
  assert.equal(c1.telemetry.events[0].payload, '');
  // Two coglets on one device share exactly one device node.
  assert.equal(model.childrenMap.get(`device:${D}`).length, 2);
});

test('missing usage and process stay null/unknown, never zero or fabricated', () => {
  const raw = fixture();
  delete raw.process;
  for (const t of raw.targets) delete t.usage;
  const snap = at(raw);
  const model = normalizeSnapshot(snap);
  const hub = model.nodes.get(`hub:${H}`);
  assert.equal(hub.load, null);
  assert.match(hub.subtitle, /— tok\/m · CPU — · RSS —/);
  for (const m of hub.telemetry.metrics) assert.deepEqual(m.windows, {});
  assert.equal(model.nodes.get(C2).status, 'unknown'); // no fresh health => unknown, not stopped
});

test('an honest idle zero is distinct from unknown', () => {
  const raw = fixture();
  raw.targets[0].usage.tokens_per_min = 0;
  const c1 = normalizeSnapshot(at(raw)).nodes.get(C1);
  assert.equal(c1.load.tokensPerMin, 0);
  assert.equal(c1.telemetry.metrics[0].windows['1h'][0].v, 0);
});

test('pending becomes stats.waiting only where a fresh status reports it', () => {
  const model = normalizeSnapshot(at(fixture()));
  const c1 = model.nodes.get(C1);
  assert.equal(c1.stats.waiting, 0);
  assert.equal(c1.stats.at, NOW * 1000);
  assert.equal(c1.stats.steps, null);
  assert.equal(model.nodes.get(C2).stats, null);
  assert.equal(model.nodes.get(`hub:${H}`).stats, null);
  assert.equal(model.nodes.get(`device:${D}`).stats, null);
  for (const pending of [undefined, null, -1, '2', Number.NaN, Number.POSITIVE_INFINITY]) {
    const raw = fixture();
    raw.targets[0].status.pending = pending;
    assert.equal(normalizeSnapshot(at(raw)).nodes.get(C1).stats, null, String(pending));
  }
});

test('the table shows WAIT per coglet and summed on the device and hub', () => {
  const raw = fixture();
  raw.targets[0].status.pending = 2;
  raw.targets[1].status = { state: 'paused', step: '1', pending: 3 };
  const rows = rowsOf(normalizeSnapshot(at(raw)), new Rates());
  assert.equal(rows.get(C1).own.waiting, 2);
  assert.equal(rows.get(`device:${D}`).sum.waiting, 5);
  assert.equal(rows.get(`hub:${H}`).sum.waiting, 5);
  assert.ok(rows.get(`hub:${H}`).container && rows.get(`device:${D}`).container);
  assert.ok(tellingColumns(rows).some(c => c.key === 'waiting'));
});

test('rejects negative, non-finite and non-numeric numerics as unknown', () => {
  const raw = fixture();
  raw.process = { cpu_pct: -1, rss_bytes: 'big' };
  raw.targets[0].usage.tokens_per_min = Number.POSITIVE_INFINITY;
  const model = normalizeSnapshot(at(raw));
  assert.equal(model.nodes.get(C1).load, null);
  assert.match(model.nodes.get(`hub:${H}`).subtitle, /CPU — · RSS —/);
});

test('fails closed on stale, future, error, version, identity and bound violations', () => {
  const bad = [
    raw => { raw.published_at = NOW - 9; },
    raw => { raw.published_at = NOW + 3; },
    raw => { raw.published_at = 1.5; },
    raw => { raw.error = 'router metadata unavailable'; },
    raw => { raw.version = 2; },
    raw => { raw.hub = 'nope'; },
    raw => { raw.session = 'nope'; },
    raw => { raw.targets = []; },
    raw => { raw.targets = Array.from({ length: 17 }, (_, i) => ({ ...raw.targets[0], coglet: `coglet:${String(i).padStart(2, '0').repeat(32)}` })); },
    raw => { raw.targets[1].coglet = raw.targets[0].coglet; },
    raw => { raw.targets[0].coglet = 'coglet:short'; },
    raw => { raw.targets[0].device = 'x'; },
    raw => { raw.targets[0].connected = 'yes'; },
  ];
  for (const mutate of bad) {
    const raw = fixture();
    mutate(raw);
    assert.throws(() => at(raw), undefined, mutate.toString());
  }
  assert.throws(() => consoleToSnapshot(null), /object/);
  assert.throws(() => consoleToSnapshot([]), /object/);
  assert.doesNotThrow(() => at(fixture(), NOW + 8)); // exactly at the freshness bound
});

test('a new producer session is a new scope; the same session keeps scope', () => {
  const a = at(fixture());
  const same = at({ ...fixture(), published_at: NOW + 1 }, NOW + 1);
  const restarted = at({ ...fixture(), session: 'ff'.repeat(32) });
  assert.equal(a.scope, same.scope);
  assert.notEqual(a.scope, restarted.scope);
});

test('adapter is read-only: no input mutation and output carries no hosting capabilities', () => {
  const raw = fixture();
  const before = JSON.stringify(raw);
  const snap = at(raw);
  assert.equal(JSON.stringify(raw), before);
  assert.ok(!JSON.stringify(snap).includes('payload":"private'));
  assert.deepEqual(snap.edges, []);
});

test('formatters render %, bytes and tok/m units without NaN', () => {
  assert.equal(fmtRate(12.34, '%'), '12.3%');
  assert.equal(fmtRate(150 * 1024 * 1024, 'B'), '150.0 MiB');
  assert.equal(fmtRate(512, 'B'), '512 B');
  assert.equal(fmtRate(null, 'B'), '—');
  assert.equal(fmtRate(1200, 'tok/m'), '1.2k tok/m');
  assert.equal(fmtBytes(2 * 1024 ** 3), '2.0 GiB');
  assert.equal(fmtBytes(undefined), '—');
  assert.equal(fmtPct(Number.NaN), '—');
});
