import test from 'node:test';
import assert from 'node:assert/strict';
import {Runner} from '../runner.mjs';
import {place, key} from '../_toolbox.mjs';
import {snapshot, advance, building, receipt} from './fixtures.mjs';

const make = (act, options = {}) => new Runner(() => ({act}), {planId: 'p1', streamId: 'world-seat-1', ...options});
const conveyor = () => place('conveyor', {x: 2, y: 2});
test('accepted -> remainingIndices -> only subsequent observed succeeded/OK', () => {
  const r = make([conveyor(), place('duo', {x: 4, y: 4})]);
  let s = snapshot(), out = r.step(s), d = out.commands[0];
  assert.equal(d.command[0], 'buildBlock');
  s.slice.buildings.push(building('conveyor', 2, 2));
  out = r.step(s, [receipt(d)]);
  assert.deepEqual(out.remainingIndices, [0, 1]);
  assert.equal(out.results[0].status, 'accepted');
  assert.deepEqual(out.commands, []);
  out = r.step(advance(s, 2));
  assert.deepEqual(out.remainingIndices, [1]);
  assert.deepEqual(out.results.map(x => [x.status, x.reasonCode]), [['succeeded', 'OK']]);
  assert.equal(out.commands[0].index, 1);
});
test('queue absence and partial construction are not completion; no resend when uncertain', () => {
  const r = make([conveyor()]);
  const s = snapshot(), d = r.step(s).commands[0];
  for (let tick = 2; tick < 5; tick++) assert.equal(r.step(advance(s, tick)).commands.length, 0);
  const partial = advance(s, 5); partial.slice.buildings.push(building('conveyor', 2, 2, {progress: 0.5}));
  assert.deepEqual(r.step(partial, [receipt(d)]).remainingIndices, [0]);
  assert.deepEqual(r.step(advance(partial, 6)).remainingIndices, [0]);
});
test('queue-full retries at deterministic exponential tick backoff, rejects stale attempt receipts', () => {
  const r = make([conveyor()]), s = snapshot();
  const first = r.step(s).commands[0];
  assert.equal(r.step(s, [receipt(first, 'queue-full')]).commands.length, 0);
  assert.equal(r.step(advance(s, 6)).commands.length, 0);
  const second = r.step(advance(s, 7)).commands[0];
  assert.equal(second.attempt, 2);
  assert.equal(r.step(advance(s, 8), [receipt(first)]).results.length, 0);
  assert.equal(r.step(advance(s, 8), [receipt(second, 'queue-full', 8)]).commands.length, 0);
  assert.equal(r.step(advance(s, 19)).commands.length, 0);
  assert.equal(r.step(advance(s, 20)).commands[0].attempt, 3);
});
test('invalid-place reroutes with deterministic blocked tile and a fresh intent identity', () => {
  const r = new Runner(obs => ({act: [place('conveyor', {x: obs.blocked.has('2,2') ? 3 : 2, y: 2})]}),
    {planId: 'p1', streamId: 'w'});
  const s = snapshot(), first = r.step(s).commands[0];
  r.step(s, [receipt(first, 'invalid-place')]);
  const second = r.step(advance(s, 2)).commands[0];
  assert.deepEqual(second.command.slice(2, 4), [3, 2]);
  assert.notEqual(second.intentId, first.intentId);
});
test('builder-dead pauses until a fresh live builder, then reanchors without losing pending indices', () => {
  const r = make([conveyor()]), s = snapshot(), d = r.step(s).commands[0];
  assert.equal(r.step(s, [receipt(d, 'builder-dead')]).status, 'paused');
  assert.equal(r.step(advance(s, 2)).status, 'paused');
  const dead = advance(s, 3); dead.slice.units = [];
  assert.equal(r.step(dead).status, 'paused');
  const live = advance(s, 4); live.summary.controlled = live.slice.units[0][0] = 8;
  const out = r.step(live);
  assert.equal(out.commands.length, 1);
  assert.deepEqual(out.remainingIndices, [0]);
  assert.equal(out.mem.anchor.core, '12,12');
});
for (const native of ['invalid-break', 'invalid-order', 'unsupported-config']) test(`${native} is terminal, preserved verbatim`, () => {
  const r = make([conveyor()]), s = snapshot(), d = r.step(s).commands[0];
  const out = r.step(s, [receipt(d, native)]);
  assert.equal(out.status, 'failed'); assert.equal(out.error, native);
  assert.equal(out.results[0].nativeStatus, native);
  assert.deepEqual(r.step(advance(s, 2)).commands, []);
});
test('open_panel refuses cleanly and never translates to tap', () => {
  const out = make([{type: 'open_panel', target: {x: 12, y: 12}, panel: 'core'}]).step(snapshot());
  assert.equal(out.error, 'UNSUPPORTED_OPEN_PANEL'); assert.deepEqual(out.commands, []);
  assert.deepEqual(out.remainingIndices, [0]);
});
test('rejects regressing/reset ticks and foreign stream before dispatch', () => {
  const r = make([conveyor()]); r.step(snapshot(10));
  assert.throws(() => r.step(snapshot(9)), /REGRESSION/);
  assert.throws(() => r.step(snapshot(11), [], 'other-world'), /STREAM_CHANGED/);
});
test('foreign, future and early succeeded receipts cannot discharge admitted intent', () => {
  const r = make([conveyor()]), s = snapshot(), d = r.step(s).commands[0];
  for (const f of [{...receipt(d), planId: 'other'}, {...receipt(d), intentId: 'other'},
    {...receipt(d), stateVersion: 99}, {...receipt(d), stateVersion: 0},
    {...receipt(d), status: 'succeeded', reasonCode: 'OK'}]) {
    assert.equal(r.step(s, [f]).results.length, 0);
  }
  assert.equal(r.step(s, [receipt(d)]).results[0].status, 'accepted');
  assert.deepEqual(r.step(advance(s, 2), [{...receipt(d), stateVersion: 2, status: 'succeeded', reasonCode: 'OK'}]).remainingIndices, [0]);
});
test('processor completion requires admitted, later authoritative OK, not tagged bytes', () => {
  const r = make([{type: 'set_processor_code', target: {x: 2, y: 2}, code: 'end'}]);
  const s = snapshot(), d = r.step(s).commands[0]; r.step(s, [receipt(d)]);
  assert.deepEqual(r.step(advance(s, 2)).remainingIndices, [0]);
  const out = r.step(advance(s, 3), [{...receipt(d), stateVersion: 3, status: 'succeeded', reasonCode: 'OK'}]);
  assert.equal(out.status, 'succeeded');
});
test('multi-tick simulated build/break/config execution preserves dependencies', () => {
  const acts = [conveyor(), {type: 'configure', target: {x: 2, y: 2}, config: {kind: 'text', value: 'hello'}},
    {type: 'deconstruct', target: {x: 2, y: 2}}];
  const r = make(acts); let s = snapshot(), out = r.step(s), completed = [];
  for (let n = 0; n < acts.length; n++) {
    const d = out.commands[0]; assert.equal(d.index, n);
    const admitted = r.step(s, [receipt(d)]); assert.ok(admitted.remainingIndices.includes(n));
    s = advance(s, s.summary.stateVersion + 1);
    if (n === 0) s.slice.buildings.push(building('conveyor', 2, 2));
    if (n === 1) s.slice.buildings.find(b => b[2] === 2)[12] = [7, 'hello'];
    if (n === 2) s.slice.buildings = s.slice.buildings.filter(b => key({x: b[2], y: b[3]}) !== '2,2');
    out = r.step(s); completed.push(...out.results.filter(x => x.status === 'succeeded').map(x => x.index));
  }
  assert.deepEqual(completed, [0, 1, 2]); assert.equal(out.status, 'succeeded');
});
