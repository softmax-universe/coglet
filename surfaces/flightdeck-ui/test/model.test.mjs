import {test} from 'node:test';
import assert from 'node:assert/strict';
import {HistoryRing, busPayload, latencySummary, taskStatus} from '../model.mjs';

test('chat keeps complete last 100 messages, replay replaces by ID, snapshots are detached', () => {
  const ring = new HistoryRing();
  ring.append(Array.from({length: 125}, (_, id) => ({id, role: id % 2 ? 'assistant' : 'user', text: `Full message ${id}`})));
  assert.equal(ring.snapshot().length, 100); assert.equal(ring.snapshot()[0].id, 25);
  ring.append([{id: 124, text: 'Updated full response'}]);
  const rows = ring.snapshot(); assert.equal(rows.length, 100); assert.equal(rows.at(-1).text, 'Updated full response');
  rows[0].text = 'mutated'; assert.equal(ring.snapshot()[0].text, 'Full message 25');
  ring.clear(); assert.deepEqual(ring.snapshot(), []); assert.throws(() => new HistoryRing(0));
});
test('latency ignores missing/negative values and uses nearest-rank percentiles', () => {
  const turns = Array.from({length: 100}, (_, i) => ({submit_to_ack_ms: i, submit_to_first_reply_ms: i + 1}));
  assert.deepEqual(latencySummary(turns), {ack: 99, reply: 100, p50: 50, p95: 95, count: 100});
  assert.deepEqual(latencySummary([{submit_to_ack_ms: null, submit_to_first_reply_ms: -1}]), {ack: null, reply: null, p50: null, p95: null, count: 0});
});
test('failure is never converted to done by terminal phase or finished children', () => {
  for (const status of ['failed', 'refused', 'timed_out', 'deadline']) assert.deepEqual(taskStatus({status, phase: 'ended', children: [{status: 'done'}]}), {text: status, tone: 'error'});
  assert.equal(taskStatus({phase: 'ended'}).text, 'unknown');
});
test('bus unwraps event payload but not arbitrary objects', () => {
  assert.deepEqual(busPayload({data: {publisher: 'fast', event: {params: {text: 'hello'}}}}), {text: 'hello'});
  assert.deepEqual(busPayload({data: {event: {payload: false}}}), false);
  assert.deepEqual(busPayload({data: {value: 1}}), {value: 1});
});
