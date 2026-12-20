import assert from 'node:assert/strict';
import test from 'node:test';
import { consoleToSnapshot, fmtBytes, fmtPct } from '../console-adapter.mjs';
import { normalizeSnapshot } from '../model.mjs';

const H = 'aa'.repeat(32);
const D = 'bb'.repeat(32);
const D2 = 'b2'.repeat(32);
const C1 = `coglet:${'cc'.repeat(32)}`;
const C2 = `coglet:${'c2'.repeat(32)}`;
const C3 = `coglet:${'c3'.repeat(32)}`;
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

/** Convert, then prove the UI model accepts the snapshot; returns both. */
function build(raw) {
  const snap = consoleToSnapshot(raw, { nowSec: NOW });
  const model = normalizeSnapshot(snap);
  return { snap, model };
}
const target = (coglet, device, over = {}) => ({ coglet, device, connected: true, status: null, events: [], ...over });
const single = t => ({ ...fixture(), targets: [t] });

test('lifecycle status mapping is table-driven; anything unrecognised is unknown', () => {
  const cases = [
    [{ state: 'running' }, 'healthy'],
    [{ state: 'paused' }, 'attention'],
    [{ state: 'faulted' }, 'degraded'],
    [{ state: 'stopped' }, 'stopped'],
    [{ state: 'weird' }, 'unknown'],
    [{}, 'unknown'],
    [null, 'unknown'],
    [undefined, 'unknown'],
    ['running', 'unknown'], // non-object status is never trusted
    [42, 'unknown'],
  ];
  for (const [status, expected] of cases) {
    const { snap, model } = build(single(target(C1, D, { status })));
    const node = snap.root.children[0].children[0];
    assert.equal(node.status, expected, JSON.stringify(status));
    assert.equal(model.nodes.get(C1).status, expected, `model ${JSON.stringify(status)}`);
  }
});

test('device status: any disconnected target makes it unknown, and order does not restore it', () => {
  const mk = (a, b) => ({ ...fixture(), targets: [target(C1, D, { connected: a }), target(C2, D, { connected: b })] });
  const dev = raw => build(raw).snap.root.children[0];
  assert.equal(dev(mk(false, true)).status, 'unknown'); // connected AFTER disconnected stays unknown
  assert.equal(dev(mk(true, false)).status, 'unknown');
  assert.equal(dev(mk(false, false)).status, 'unknown');
  assert.equal(dev(mk(true, true)).status, 'healthy');
  // Device status does not depend on target lifecycle, only on connectivity.
  const faulted = { ...fixture(), targets: [target(C1, D, { status: { state: 'faulted' } })] };
  assert.equal(dev(faulted).status, 'healthy');
});

test('hub status is always healthy, even when every target is disconnected or faulted', () => {
  const raw = { ...fixture(), targets: [target(C1, D, { connected: false, status: { state: 'faulted' } })] };
  const { snap, model } = build(raw);
  assert.equal(snap.root.status, 'healthy');
  assert.equal(model.nodes.get(`hub:${H}`).status, 'healthy');
  assert.match(snap.root.children[0].children[0].subtitle, /^disconnected · /);
});

test('tok/m rollups: null-only device has no load, numeric device sums, hub sums numeric devices only', () => {
  const raw = {
    ...fixture(),
    targets: [
      target(C1, D, { usage: {} }),
      target(C2, D, { usage: { tokens_per_min: -5 } }),
      target(C3, D2, { usage: { tokens_per_min: 20000 } }),
      target(`coglet:${'c4'.repeat(32)}`, D2, { usage: { tokens_per_min: 20000 } }),
    ],
  };
  const { snap, model } = build(raw);
  const [nullDev, numDev] = snap.root.children;
  assert.equal(nullDev.subtitle, '— tok/m');
  assert.equal(nullDev.load, undefined);
  assert.equal(model.nodes.get(nullDev.id).load, null);
  assert.equal(numDev.subtitle, '40000 tok/m');
  assert.deepEqual(numDev.load, { tokensPerMin: 40000, runsPerMin: null, maxTokens: 40000, maxRuns: 60 });
  assert.equal(snap.root.load.tokensPerMin, 40000);
  assert.equal(snap.root.load.maxTokens, 40000);
  assert.match(snap.root.subtitle, /^40000 tok\/m · /);
});

test('maxTokens floors at 35000 for small sums', () => {
  const { snap } = build({ ...fixture(), targets: [target(C1, D, { usage: { tokens_per_min: 10 } })] });
  assert.equal(snap.root.children[0].load.maxTokens, 35000);
  assert.equal(snap.root.load.maxTokens, 35000);
  assert.equal(snap.root.children[0].children[0].load.maxTokens, 35000);
});

test('an idle zero is reported as 0 tok/m, not the unknown dash', () => {
  const { snap, model } = build({ ...fixture(), targets: [target(C1, D, { usage: { tokens_per_min: 0 } })] });
  const dev = snap.root.children[0];
  assert.equal(dev.subtitle, '0 tok/m');
  assert.equal(dev.load.tokensPerMin, 0);
  assert.equal(dev.children[0].subtitle, 'connected · 0 tok/m');
  assert.match(snap.root.subtitle, /^0 tok\/m · /);
  assert.equal(model.nodes.get(`hub:${H}`).load.tokensPerMin, 0);
});

test('events are sliced to 64 and mapped with clipped/defaulted fields', () => {
  const events = Array.from({ length: 70 }, (_, i) => ({ source: 's', seq: String(i), kind: 'k' }));
  const { snap } = build(single(target(C1, D, { events })));
  const mapped = snap.root.children[0].children[0].telemetry.events;
  assert.equal(mapped.length, 64);
  assert.equal(mapped[63].summary, 'Observed delivery #63');

  const odd = [
    { kind: 'x'.repeat(300), source: 'src', seq: 'abc' },
    { kind: 42, source: 7, seq: 9 }, // non-string kind/source -> defaults; non-string seq -> index
    { seq: 'z' },
    null,
  ];
  const ev = build(single(target(C1, D, { events: odd }))).snap.root.children[0].children[0].telemetry.events;
  assert.equal(ev.length, 4);
  assert.equal(ev[0].type.length, 128);
  assert.equal(ev[0].type, 'x'.repeat(128));
  assert.equal(ev[0].source, 'src');
  assert.equal(ev[0].summary, 'Observed delivery #abc');
  assert.equal(ev[1].type, 'event');
  assert.equal(ev[1].source, '');
  assert.equal(ev[1].summary, 'Observed delivery #1');
  assert.equal(ev[2].type, 'event');
  assert.equal(ev[2].summary, 'Observed delivery #z');
  assert.equal(ev[3].type, 'event'); // null entry tolerated via optional chaining
  assert.equal(ev[3].summary, 'Observed delivery #3');
  for (const e of [...mapped, ...ev]) {
    assert.equal(e.payload, '');
    assert.equal(e.kind, 'signal');
  }
});

test('non-array events yield an empty list', () => {
  const { snap } = build(single(target(C1, D, { events: 'nope' })));
  assert.deepEqual(snap.root.children[0].children[0].telemetry.events, []);
});

test('description renders step/pending with em-dash fallbacks and a no-report message', () => {
  const desc = status => build(single(target(C1, D, { status }))).snap.root.children[0].children[0].description;
  assert.equal(desc({ state: 'running', step: '7', pending: 0 }), 'step 7 \u00b7 pending 0');
  assert.equal(desc({ state: 'running' }), 'step \u2014 \u00b7 pending \u2014');
  assert.equal(desc({}), 'step \u2014 \u00b7 pending \u2014');
  assert.equal(desc(null), 'No fresh health report');
  // Pin current behavior: a non-object status is treated as absent.
  assert.equal(desc('running'), 'No fresh health report');
});

test('fmtBytes unit boundaries', () => {
  assert.equal(fmtBytes(0), '0 B');
  assert.equal(fmtBytes(1023), '1023 B');
  assert.equal(fmtBytes(1024), '1.0 KiB');
  assert.equal(fmtBytes(1024 ** 2 - 1), '1024.0 KiB'); // pin current rounding at the MiB edge
  assert.equal(fmtBytes(1024 ** 2), '1.0 MiB');
  assert.equal(fmtBytes(1024 ** 3 - 1), '1024.0 MiB'); // pin current rounding at the GiB edge
  assert.equal(fmtBytes(1024 ** 3), '1.0 GiB');
  assert.equal(fmtBytes(null), '\u2014');
  assert.equal(fmtBytes(undefined), '\u2014');
  assert.equal(fmtBytes(Number.NaN), '\u2014');
  assert.equal(fmtBytes(Number.POSITIVE_INFINITY), '\u2014');
});

test('fmtPct renders one decimal and dashes for unknowns', () => {
  assert.equal(fmtPct(null), '\u2014');
  assert.equal(fmtPct(undefined), '\u2014');
  assert.equal(fmtPct(Number.NaN), '\u2014');
  assert.equal(fmtPct(12.345), '12.3%');
  assert.equal(fmtPct(0), '0.0%');
});

test('invalid process cpu/rss render dashes in the hub subtitle', () => {
  const variants = [
    { cpu_pct: -1, rss_bytes: -1 },
    { cpu_pct: Number.NaN, rss_bytes: Number.NaN },
    { cpu_pct: 'x', rss_bytes: null },
    {},
  ];
  for (const process of variants) {
    const { snap, model } = build({ ...fixture(), process });
    assert.match(snap.root.subtitle, /CPU \u2014 \u00b7 RSS \u2014$/, JSON.stringify(process));
    for (const m of model.nodes.get(`hub:${H}`).telemetry.metrics.filter(m => m.key !== 'tokens_per_min')) {
      assert.deepEqual(m.windows, {});
    }
  }
  const { snap } = build({ ...fixture(), process: { cpu_pct: 0, rss_bytes: 0 } });
  assert.match(snap.root.subtitle, /CPU 0\.0% \u00b7 RSS 0 B$/); // zero is a real sample, not unknown
});
