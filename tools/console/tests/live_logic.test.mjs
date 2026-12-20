// Run from the repo root: node --test tools/console/tests/*.test.mjs
// or from tools/console:     node --test
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  ACTIVITY_MS, MAX_SEEN_EVENTS, LOG_WINDOW, PRESENCE_LABELS, presenceLabel, eventKey, edgeKey,
  recordEvents, decayActivity, edgeFlow, applyActivity, hexToBytes, appendTail,
} from '../live_logic.js';
import {presenceOf} from '../model.js';

const ev = (source, target, seq, correlation_id = 'c') => ({source, target, seq, correlation_id});
const hex = s => Buffer.from(s, 'utf8').toString('hex');

test('constants match the documented live-follow contract', () => {
  assert.equal(ACTIVITY_MS, 1800);
  assert.equal(MAX_SEEN_EVENTS, 2048);
  assert.equal(LOG_WINDOW, 2048);
});

test('event key is stable and distinguishes every identity field', () => {
  assert.equal(eventKey(ev('a', 'b', 1, 'x')), '["a","b",1,"x"]');
  const keys = new Set([ev('a', 'b', 1, 'x'), ev('b', 'a', 1, 'x'), ev('a', 'b', 2, 'x'), ev('a', 'b', 1, 'y')].map(eventKey));
  assert.equal(keys.size, 4);
  // Separator-injection must not collide: JSON array quoting keeps fields apart.
  assert.notEqual(eventKey(ev('a|b', 'c', 1)), eventKey(ev('a', 'b|c', 1)));
  assert.equal(edgeKey('a', 'b'), 'a|b');
});

test('a new event marks its edge active at the poll time', () => {
  const seen = new Set(), activity = new Map();
  recordEvents([ev('a', 'b', 1)], seen, activity, 1000);
  assert.equal(activity.get('a|b'), 1000);
  assert.equal(seen.size, 1);
  assert.equal(edgeFlow(activity, 'a', 'b', 1000), 'active');
  assert.equal(edgeFlow(activity, 'b', 'a', 1000), 'idle');
});

test('re-delivered events are de-duplicated and do not refresh activity', () => {
  const seen = new Set(), activity = new Map();
  recordEvents([ev('a', 'b', 1)], seen, activity, 1000);
  recordEvents([ev('a', 'b', 1), ev('a', 'b', 1)], seen, activity, 2500);
  assert.equal(seen.size, 1);
  assert.equal(activity.get('a|b'), 1000);
  // A genuinely new seq on the same edge does refresh it.
  recordEvents([ev('a', 'b', 2)], seen, activity, 2500);
  assert.equal(seen.size, 2);
  assert.equal(activity.get('a|b'), 2500);
});

test('duplicates inside a single batch count once', () => {
  const seen = new Set(), activity = new Map();
  recordEvents([ev('a', 'b', 1), ev('a', 'b', 1)], seen, activity, 5);
  assert.equal(seen.size, 1);
});

test('flow is active strictly inside the 1800ms window and idle at the boundary', () => {
  const activity = new Map([['a|b', 1000]]);
  assert.equal(edgeFlow(activity, 'a', 'b', 1000), 'active');
  assert.equal(edgeFlow(activity, 'a', 'b', 2799), 'active');
  assert.equal(edgeFlow(activity, 'a', 'b', 2800), 'idle');
  assert.equal(edgeFlow(activity, 'a', 'b', 9999), 'idle');
});

test('decay drops only entries strictly older than the window', () => {
  const activity = new Map([['old', 0], ['edge', 200], ['fresh', 1900]]);
  decayActivity(activity, 2000);
  assert.deepEqual([...activity.keys()], ['edge', 'fresh']);
  decayActivity(activity, 2001);
  assert.deepEqual([...activity.keys()], ['fresh']);
  decayActivity(activity, 1900 + 1800);
  assert.deepEqual([...activity.keys()], ['fresh']);
  decayActivity(activity, 1900 + 1801);
  assert.equal(activity.size, 0);
});

test('seenEvents is capped at 2048 and evicts oldest first', () => {
  const seen = new Set(), activity = new Map();
  const batch = Array.from({length: MAX_SEEN_EVENTS + 5}, (_, i) => ev('a', 'b', i));
  recordEvents(batch, seen, activity, 1);
  assert.equal(seen.size, MAX_SEEN_EVENTS);
  for (let i = 0; i < 5; i++) assert.equal(seen.has(eventKey(batch[i])), false, `seq ${i} evicted`);
  for (let i = 5; i < batch.length; i++) assert.equal(seen.has(eventKey(batch[i])), true, `seq ${i} kept`);
});

test('an evicted event is treated as new again when re-delivered', () => {
  const seen = new Set(), activity = new Map();
  recordEvents([ev('a', 'b', 0)], seen, activity, 10, 2);
  recordEvents([ev('a', 'b', 1), ev('a', 'b', 2)], seen, activity, 20, 2);
  assert.equal(seen.has(eventKey(ev('a', 'b', 0))), false);
  recordEvents([ev('a', 'b', 0)], seen, activity, 30, 2);
  assert.equal(activity.get('a|b'), 30);
  assert.equal(seen.size, 2);
});

test('cap exactly at the limit evicts nothing', () => {
  const seen = new Set(), activity = new Map();
  recordEvents(Array.from({length: MAX_SEEN_EVENTS}, (_, i) => ev('a', 'b', i)), seen, activity, 1);
  assert.equal(seen.size, MAX_SEEN_EVENTS);
  assert.equal(seen.has(eventKey(ev('a', 'b', 0))), true);
});

test('applyActivity stamps every edge active|idle and decays stale activity', () => {
  const seen = new Set(), activity = new Map();
  const edges = () => [{id: 'e1', source: 'a', target: 'b'}, {id: 'e2', source: 'b', target: 'c'}];
  let es = edges();
  applyActivity(es, [ev('a', 'b', 1)], seen, activity, 1000);
  assert.deepEqual(es.map(e => e.flow), ['active', 'idle']);
  es = edges();
  applyActivity(es, [ev('a', 'b', 1), ev('b', 'c', 1)], seen, activity, 2000);
  assert.deepEqual(es.map(e => e.flow), ['active', 'active']);
  es = edges();
  applyActivity(es, [], seen, activity, 2900); // a|b at 1000 is 1900ms old
  assert.deepEqual(es.map(e => e.flow), ['idle', 'active']);
  assert.equal(activity.has('a|b'), false);
  es = edges();
  applyActivity(es, [], seen, activity, 3801); // b|c at 2000 is 1801ms old
  assert.deepEqual(es.map(e => e.flow), ['idle', 'idle']);
  assert.equal(activity.size, 0);
});

test('events on nonexistent edges are tracked but do not flow anywhere', () => {
  const seen = new Set(), activity = new Map();
  const es = [{id: 'e1', source: 'a', target: 'b'}];
  applyActivity(es, [ev('x', 'y', 1)], seen, activity, 0);
  assert.equal(es[0].flow, 'idle');
  assert.equal(activity.get('x|y'), 0);
});

test('flow is directional: b->a activity does not light a->b', () => {
  const seen = new Set(), activity = new Map();
  const es = [{source: 'a', target: 'b'}, {source: 'b', target: 'a'}];
  applyActivity(es, [ev('b', 'a', 1)], seen, activity, 0);
  assert.deepEqual(es.map(e => e.flow), ['idle', 'active']);
});

test('hexToBytes decodes pairs, empty input and odd trailing nibble', () => {
  assert.deepEqual([...hexToBytes('')], []);
  assert.deepEqual([...hexToBytes('00ff10')], [0, 255, 16]);
  assert.deepEqual([...hexToBytes('DEADbeef')], [0xde, 0xad, 0xbe, 0xef]);
  assert.deepEqual([...hexToBytes('abc')], [0xab]);
  assert.ok(hexToBytes('41') instanceof Uint8Array);
});

test('appendTail decodes utf-8 and appends to the previous text', () => {
  assert.equal(appendTail(undefined, hex('hello')), 'hello');
  assert.equal(appendTail(null, hex('hello')), 'hello');
  assert.equal(appendTail('hello ', hex('world')), 'hello world');
  assert.equal(appendTail('x', ''), 'x');
  assert.equal(appendTail(undefined, hex('h\u00e9llo \u2603')), 'h\u00e9llo \u2603');
});

test('appendTail keeps only the last 2048 characters', () => {
  const full = 'a'.repeat(LOG_WINDOW);
  assert.equal(appendTail(full, hex('b')).length, LOG_WINDOW);
  assert.equal(appendTail(full, hex('b')), 'a'.repeat(LOG_WINDOW - 1) + 'b');
  const big = appendTail('', hex('x'.repeat(5000)));
  assert.equal(big.length, LOG_WINDOW);
  assert.equal(big, 'x'.repeat(LOG_WINDOW));
  // Exactly at the limit is untouched; one over drops the oldest char.
  assert.equal(appendTail('', hex('y'.repeat(LOG_WINDOW))).length, LOG_WINDOW);
  const over = appendTail('1', hex('z'.repeat(LOG_WINDOW)));
  assert.equal(over, 'z'.repeat(LOG_WINDOW));
});

test('appendTail window is per-call and chains across successive tails', () => {
  let text;
  for (let i = 0; i < 5; i++) text = appendTail(text, hex(String(i).repeat(1000)));
  assert.equal(text.length, LOG_WINDOW);
  assert.ok(text.endsWith('4'.repeat(1000)));
  assert.equal(text, '2'.repeat(48) + '3'.repeat(1000) + '4'.repeat(1000));
});

test('presence labels cover every visible state; absent has no badge', () => {
  assert.equal(presenceLabel('present'), 'PRESENT');
  assert.equal(presenceLabel('attention'), 'ATTENTION');
  assert.equal(presenceLabel('aggregate'), 'PRESENT \u00b7 DESCENDANTS');
  assert.equal(presenceLabel('unknown'), '? PRESENCE UNKNOWN');
  assert.equal(presenceLabel('absent'), undefined);
  assert.equal(presenceLabel('toString'), undefined);
  assert.deepEqual(Object.keys(PRESENCE_LABELS).sort(), ['aggregate', 'attention', 'present', 'unknown']);
  assert.ok(Object.isFrozen(PRESENCE_LABELS));
});

test('presenceOf states from model.js all map to the expected label', () => {
  const nodes = [
    {id: 'world', children: ['dev']}, {id: 'dev', children: ['rt']}, {id: 'rt', children: ['c1', 'c2', 'c3']},
    {id: 'c1', children: []}, {id: 'c2', children: []}, {id: 'c3', children: []},
  ];
  const known = {nodes, presence: {known: true, attention: 'c1', present: ['c2'], limit: 8}};
  const got = id => presenceLabel(presenceOf(known, id));
  assert.equal(got('c1'), 'ATTENTION');
  assert.equal(got('c2'), 'PRESENT');
  assert.equal(got('c3'), undefined);
  assert.equal(got('rt'), 'PRESENT \u00b7 DESCENDANTS');
  assert.equal(got('world'), 'PRESENT \u00b7 DESCENDANTS');
  const unknown = {nodes, presence: {known: false, attention: null, present: [], limit: 8}};
  for (const n of nodes) assert.equal(presenceLabel(presenceOf(unknown, n.id)), '? PRESENCE UNKNOWN');
});
