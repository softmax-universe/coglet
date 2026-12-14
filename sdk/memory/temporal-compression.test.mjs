// Run: node --test sdk/memory/temporal-compression.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { TemporalTimeline, TemporalError, fallbackSummary, renderTimeline } from './temporal-compression.mjs';

const feed = (t, n, opts = {}) => {
  const start = t.totalEvents;
  for (let i = start; i < start + n; i++) t.append(1000 + i * 10, `event ${i}: agent moved to x=${i} z=${i * 2}`, opts);
};
const bound = (c) => (c.l1_limit + c.l2_limit) * (c.max_summary_chars + 96) + c.hot_limit * 128 + 2048;

test('100+ events roll L0 -> L1 -> L2', () => {
  const t = new TemporalTimeline();
  feed(t, 120);
  assert.equal(t.totalEvents, 120);
  assert.equal(t.l0.length, 20);
  assert.ok(t.l1.length >= 1 && t.l1.length <= 8);
  assert.ok(t.l2.length >= 1);
  assert.equal(t.l2[0].children.length, 4);
  assert.equal(t.archivedEventCount, 100);
  t.validate();
});

test('500+ events stay within O(log T) rendered size', () => {
  const t = new TemporalTimeline();
  const sizes = [];
  for (const target of [120, 500, 5000]) {
    feed(t, target - t.totalEvents);
    t.validate();
    assert.ok(t.l0.length <= 20 && t.l1.length <= 8 && t.l2.length <= 8);
    const len = t.render().full.length;
    assert.ok(len <= bound(t.config), `${len} at ${target}`);
    sizes.push(len);
  }
  assert.ok(sizes[2] < sizes[1] * 2, JSON.stringify(sizes));
  assert.ok(t.l2.some((s) => s.depth >= 2));
  assert.equal(t.queryEvents().length, 5000);
});

test('immutable prefix: no rollup => prefix byte-identical; folds only retire lines into new digests', () => {
  const t = new TemporalTimeline();
  feed(t, 200);
  let last = t.render().prefix;
  for (let i = 0; i < 600; i++) {
    const r = t.append(100000 + i, `later ${i}`);
    const now = t.render().prefix;
    if (r.created.length === 0) assert.equal(now, last, `step ${i}`);
    else {
      for (const old of last.split('\n').filter((l) => l.startsWith('- [s'))) {
        if (now.includes(old)) continue;
        const id = old.slice(3).split(' ')[0];
        assert.ok(t.summary(id), 'kept in archive');
        assert.ok(t.l2.some((s) => s.children.includes(id) && r.created.includes(s.id)), `${id} vanished without fold`);
      }
    }
    last = now;
  }
  t.validate();
});

test('append without rollup changes only the hot block', () => {
  const t = new TemporalTimeline();
  feed(t, 75);
  while (t.l0.length >= 20) t.append(999999, 'x');
  const a = t.render();
  t.append(1000000, 'one more hot event');
  const b = t.render();
  assert.equal(a.prefix, b.prefix);
  assert.equal(a.facts, b.facts);
  assert.notEqual(a.hot, b.hot);
  assert.ok(b.full.startsWith(a.prefix));
  assert.equal(renderTimeline(t).full, b.full);
});

test('summaries are immutable once created', () => {
  const t = new TemporalTimeline();
  feed(t, 60);
  const snap = structuredClone(t.l1);
  feed(t, 15);
  for (const old of snap) {
    const now = t.l1.find((s) => s.id === old.id);
    assert.deepEqual(now ?? t.summary(old.id), old);
  }
});

test('drill-down recovers exact original events for every L1/L2 summary', () => {
  const t = new TemporalTimeline();
  const originals = [];
  for (let i = 0; i < 700; i++) {
    const text = `evt ${i} 界 coords (${i * 3}, 64, ${-i})`;
    t.append(i, text);
    originals.push(text);
  }
  for (const s of [...t.l1, ...t.l2]) {
    const evs = t.eventsFor(s.id);
    assert.equal(evs.length, s.event_count);
    assert.equal(evs[0].seq, s.first_seq);
    assert.equal(evs.at(-1).seq, s.last_seq);
    evs.forEach((e, i) => {
      assert.equal(e.text, originals[e.seq - 1]);
      if (i) assert.equal(e.seq, evs[i - 1].seq + 1);
    });
  }
  assert.equal(t.eventsFor('e1').length, 1);
  assert.equal(t.eventsFor('s1-1').length, 10);
  assert.throws(() => t.eventsFor('nope'), (e) => e instanceof TemporalError && e.code === 'unknown_id');
  assert.deepEqual(t.queryEvents({ keyword: 'EVT 5 ' }).map((e) => e.id), ['e6']);
  assert.equal(t.queryEvents({ range: [10, 14] }).length, 5);
  assert.equal(t.queryEvents({ range: [10, 14], keyword: 'evt 12' }).length, 1);
});

test('fact hook fires on L0 -> L1 promotion; facts survive compression', () => {
  let calls = 0;
  const facts = (events) => {
    calls++;
    return events.flatMap((e) => [
      ...(e.text.includes('LANDMARK') ? [{ kind: 'landmark', key: `landmark-${e.seq}`, value: e.text }] : []),
      ...(e.text.includes('prefers') ? [{ kind: 'preference', key: 'pref', value: e.text }] : []),
    ]);
  };
  const hooks = { facts };
  const t = new TemporalTimeline();
  for (let i = 0; i < 20; i++) t.append(i, `noise ${i}`, { hooks });
  assert.equal(calls, 0);
  const r = t.append(21, 'LANDMARK base at (123, 64, -456)', { hooks });
  assert.equal(calls, 1);
  assert.deepEqual(r.facts_upserted, []);
  t.append(22, 'Ana prefers oak', { hooks });
  for (let i = 0; i < 300; i++) t.append(100 + i, `filler ${i}`, { hooks });
  const out = t.render().full;
  assert.ok(out.includes('landmark landmark-21: LANDMARK base at (123, 64, -456)'), out);
  assert.ok(out.includes('preference pref: Ana prefers oak'));
  assert.equal(t.facts.filter((f) => f.key === 'pref').length, 1);
  assert.ok(t.summary(t.facts.find((f) => f.key === 'pref').source));
  // A throwing hook never breaks consolidation.
  const t2 = new TemporalTimeline();
  feed(t2, 100, { hooks: { facts: () => { throw new Error('boom'); } } });
  t2.validate();
});

test('summarizer used; error/blank/promise/timeout fall back deterministically', async () => {
  const good = (r) => `LLM L${r.level} over ${r.items.length} items`;
  const t = new TemporalTimeline();
  feed(t, 30, { hooks: { summarizer: good } });
  assert.ok(t.l1.every((s) => s.method === 'injected'));
  assert.equal(t.l1[0].text, 'LLM L1 over 10 items');

  const plain = new TemporalTimeline();
  feed(plain, 700);
  for (const summarizer of [() => { throw new Error('timeout'); }, () => '  \n ', () => Promise.resolve('late'), () => null]) {
    const x = new TemporalTimeline();
    feed(x, 700, { hooks: { summarizer } });
    assert.ok([...x.l1, ...x.l2].every((s) => s.method === 'fallback'));
    assert.equal(x.serialize(), plain.serialize());
  }
  // Async path: rejection and real timeouts fall back; success is used.
  const a = new TemporalTimeline();
  for (let i = 0; i < 40; i++) {
    await a.appendAsync(i, `e ${i}`, { hooks: { summarizer: async () => 'async ok' } });
  }
  assert.ok(a.l1.every((s) => s.method === 'injected'));
  const b = new TemporalTimeline();
  for (let i = 0; i < 40; i++) {
    await b.appendAsync(i, `e ${i}`, { timeoutMs: 5, hooks: { summarizer: () => new Promise((res) => setTimeout(() => res('slow'), 200)) } });
  }
  assert.ok(b.l1.every((s) => s.method === 'fallback'));
  const c = new TemporalTimeline();
  await Promise.all(Array.from({ length: 40 }, (_, i) => c.appendAsync(i, `e ${i}`, { hooks: { summarizer: async () => { throw new Error('x'); } } })));
  assert.equal(c.totalEvents, 40);
  c.validate();
  // Overlong reply capped.
  const l = new TemporalTimeline();
  feed(l, 30, { hooks: { summarizer: () => 'a'.repeat(5000) } });
  assert.ok(Array.from(l.l1[0].text).length <= l.config.max_summary_chars);
});

test('goal boundary closes an episode early', () => {
  const t = new TemporalTimeline();
  for (let i = 0; i < 30; i++) t.append(i, `step ${i}`, { boundary: i === 2 });
  assert.equal(t.l1[0].event_count, 3);
  assert.equal(t.l1[0].last_seq, 3);
  t.validate();
});

test('serialization round-trip preserves all tiers, links and archive', () => {
  const t = new TemporalTimeline();
  feed(t, 650, { hooks: { facts: (ev) => ev.filter((e) => e.seq % 50 === 0).map((e) => ({ kind: 'fact', key: `k${e.seq}`, value: 'v' })) } });
  assert.ok(t.facts.length > 0);
  const json = t.serialize();
  const back = TemporalTimeline.deserialize(json);
  assert.equal(back.serialize(), json);
  assert.deepEqual(back.render(), t.render());
  assert.equal(JSON.stringify(t), json);
  for (const s of [...t.l1, ...t.l2]) assert.deepEqual(back.eventsFor(s.id), t.eventsFor(s.id));
  feed(t, 40);
  feed(back, 40);
  assert.equal(back.serialize(), t.serialize());
});

test('32000 generated events roundtrip, drill completely, and continue after restore', () => {
  const t = new TemporalTimeline();
  for (let i = 0; i < 32000; i++) t.append(i, `event ${i}`);
  assert.ok(t.l2.some((s) => s.depth > 256), 'exercise historical deep chapters');
  const json = t.serialize();
  const back = TemporalTimeline.deserialize(json);
  assert.equal(back.serialize(), json);
  const coverage = (timeline) => [...timeline.l2, ...timeline.l1]
    .flatMap((s) => timeline.eventsFor(s.id)).concat(timeline.l0);
  assert.deepEqual(coverage(back), back.queryEvents());
  assert.equal(back.event('e1').text, 'event 0');
  assert.equal(back.event('e32000').text, 'event 31999');
  coverage(back).forEach((e, i) => {
    assert.equal(e.seq, i + 1);
    assert.equal(e.text, `event ${i}`);
  });
  for (let i = 32000; i < 32100; i++) {
    t.append(i, `event ${i}`);
    back.append(i, `event ${i}`);
  }
  assert.equal(TemporalTimeline.deserialize(back.serialize()).serialize(), t.serialize());
  assert.equal(coverage(back).length, 32100);
});

test('drill rejects cycles, repeated coverage and dangling IDs without depth limits', () => {
  const t = new TemporalTimeline();
  feed(t, 700);
  const corrupt = (mutate) => {
    const o = t.toObject();
    mutate(o);
    assert.throws(() => TemporalTimeline.deserialize(o), (e) => e.code === 'corrupt');
  };
  corrupt((o) => { o.l2[0].children[0] = o.l2[0].id; });
  corrupt((o) => {
    const child = o.summary_archive[o.l2[0].children[0]];
    child.children[0] = o.l2[0].id;
  });
  corrupt((o) => { o.l2[0].children.push(o.l2[0].children[0]); });
  corrupt((o) => { o.l2[0].children[0] = 'missing-summary'; });
  const root = t.l2[0];
  root.children[0] = root.id;
  assert.throws(() => t.eventsFor(root.id), (e) => e.code === 'corrupt');
});

test('corrupt snapshots rejected; invalid input refused atomically', () => {
  const t = new TemporalTimeline();
  feed(t, 100);
  const json = t.serialize();
  assert.throws(() => TemporalTimeline.deserialize('{'), TemporalError);
  assert.throws(() => TemporalTimeline.deserialize(json.replace('"e1"', '"e999999"')), TemporalError);
  const o = JSON.parse(json);
  delete o.event_archive.e3;
  assert.throws(() => TemporalTimeline.deserialize(JSON.stringify(o)), TemporalError);
  const u = new TemporalTimeline();
  assert.throws(() => u.append(5, ''), (e) => e.code === 'invalid');
  u.append(5, 'a');
  assert.throws(() => u.append(4, 'b'), (e) => e.code === 'clock_regressed');
  assert.equal(u.totalEvents, 1);
  assert.throws(() => new TemporalTimeline({ rollup_chunk: 99 }), TemporalError);
  const s = new TemporalTimeline({ hot_limit: 4, rollup_chunk: 2, l1_limit: 2, l2_fanin: 2, l2_limit: 2 });
  feed(s, 300);
  s.validate();
  assert.ok(s.l0.length <= 4 && s.l1.length <= 2 && s.l2.length <= 2);
});

test('fallbackSummary is deterministic and capped', () => {
  const req = { level: 1, items: Array.from({ length: 10 }, (_, i) => [`e${i + 1}`, `text ${i}`.repeat(50)]), max_chars: 100 };
  const a = fallbackSummary(req);
  assert.equal(a, fallbackSummary(req));
  assert.ok(Array.from(a).length <= 100);
  assert.ok(a.startsWith('e1-e10 (10 events): '));
});

test('snapshot is byte-identical to the Rust TemporalTimeline for the same feed', async () => {
  const { readFile } = await import('node:fs/promises');
  const expected = await readFile(new URL('./tests/fixtures/temporal-700.json', import.meta.url), 'utf8');
  const t = new TemporalTimeline();
  feed(t, 700);
  assert.equal(t.serialize(), expected);
  assert.equal(TemporalTimeline.deserialize(expected).serialize(), expected);
});
