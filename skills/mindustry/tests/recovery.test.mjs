import test from 'node:test';
import assert from 'node:assert/strict';
import {Runner} from '../runner.mjs';
import {observe, place, fits, lower} from '../_toolbox.mjs';
import {route} from '../skills/route-conveyor-belt.mjs';
import {snapshot, advance, receipt, building, catalog} from './fixtures.mjs';

const make = (act, streamId = 'w') => new Runner(() => ({act}), {planId: 'p', streamId});
test('cross-stream receipts with identical plan IDs cannot admit work', () => {
  const act = [place('conveyor', {x: 2, y: 2})], a = make(act, 'a'), b = make(act, 'b'), s = snapshot();
  const da = a.step(s).commands[0]; b.step(s);
  assert.equal(b.step(s, [receipt(da)]).results.length, 0);
});
test('malformed, unstamped, future and wrong-version snapshot layers fail before completion', () => {
  const s = snapshot();
  for (const mutate of [s => { delete s.slice.stateVersion; }, s => {s.slice.version = 'v999';},
    s => {s.slice.buildings[0][9] = 9;}, s => {s.slice.units[0][0] = 1.5;},
    s => {s.slice.tiles[0].tile.x = 0.5;}, s => {s.slice.plans.push([1, 2, 3]);}]) {
    const copy = structuredClone(s); mutate(copy); assert.throws(() => observe(copy));
  }
  const r = make([place('conveyor', {x: 2, y: 2})]), d = r.step(s).commands[0];
  r.step(s, [receipt(d)]);
  const invalid = advance(s, 2); delete invalid.slice.stateVersion;
  invalid.slice.buildings.push(building('conveyor', 2, 2));
  assert.throws(() => r.step(invalid), /UNSTAMPED/);
  assert.deepEqual(r.step(advance(s, 2)).remainingIndices, [0]);
});
test('region/team changes cannot prove disappearing structures were deconstructed', () => {
  const s = snapshot(), r = make([{type: 'deconstruct', target: {x: 12, y: 12}}]); r.step(s);
  const other = advance(s, 2); other.slice.region.width = 16;
  assert.throws(() => r.step(other), /SCOPE_CHANGED/);
});
test('queued native plans reserve their entire footprint and prevent conflicting dispatch', () => {
  const s = snapshot(); s.slice.plans = [[3, 3, 0, 101]]; // native mechanical drill size 2
  const obs = observe(s);
  assert.equal(fits(obs, {x: 4, y: 4}), false);
  const r = make([place('conveyor', {x: 4, y: 4})]);
  assert.deepEqual(r.step(s).commands, []);
  const clear = advance(s, 2); clear.slice.plans = [];
  assert.equal(r.step(clear).commands[0].command[0], 'buildBlock');
  s.slice.buildings.push(building('mechanical-drill', 1, 2));
  const output = route(observe(s), {x: 1, y: 2, size: 2, name: 'mechanical-drill'}, obs.core);
  assert.ok(output.every(a => !obs.planTiles.has(`${a.target.x},${a.target.y}`)));
});
for (const native of ['invalid-place', 'invalid-break']) test(`native ${native} at known capacity backs off, not blacklists`, () => {
  const s = snapshot(), r = make([place('conveyor', {x: 2, y: 2})]), d = r.step(s).commands[0];
  const full = advance(s, 2); full.slice.plans = Array.from({length: 64}, (_, i) => [20 + i % 8, 20 + Math.floor(i / 8), 0, 102]);
  const rejected = r.step(full, [receipt(d, native, 2)]);
  assert.equal(rejected.error, null); assert.equal(rejected.results[0].nativeStatus, native);
  assert.deepEqual(r.step(advance(s, 7)).commands, []);
  assert.equal(r.step(advance(s, 8)).commands[0].attempt, 2);
});
test('full native queue precheck pauses admission without consuming an attempt', () => {
  const s = snapshot(); s.slice.plans = Array.from({length: 64}, (_, i) => [20 + i % 8, 20 + Math.floor(i / 8), 0, 102]);
  const r = make([place('conveyor', {x: 2, y: 2})]); assert.deepEqual(r.step(s).commands, []);
  const free = advance(s, 2); free.slice.plans = [];
  assert.equal(r.step(free).commands[0].attempt, 1);
});
test('accepted builder death recovers only when a fresh full layer proves the old queue lost', () => {
  const s = snapshot(), r = make([place('conveyor', {x: 2, y: 2})]), d = r.step(s).commands[0];
  r.step(s, [receipt(d)]);
  const dead = advance(s, 2); dead.slice.units = []; dead.summary.controlled = -1; dead.context.fullUnitLayer = true;
  assert.equal(r.step(dead).status, 'paused');
  const fresh = advance(s, 3); fresh.summary.controlled = fresh.slice.units[0][0] = 8;
  // A regional absence alone is not evidence of the old unit's death.
  assert.deepEqual(r.step(fresh).commands, []);
  fresh.context.fullUnitLayer = true;
  const recovered = r.step(advance(fresh, 4));
  assert.equal(recovered.commands[0].attempt, 2); assert.deepEqual(recovered.remainingIndices, [0]);
  r.step(advance(fresh, 4), [receipt(recovered.commands[0])]);
  const done = advance(fresh, 5); done.slice.buildings.push(building('conveyor', 2, 2));
  assert.equal(r.step(done).status, 'succeeded');
});
test('admitted work approaches native build range without resending build commands', () => {
  const s = snapshot(), r = make([place('conveyor', {x: 2, y: 2})]);
  s.catalog.unitTypes = [{name: 'alpha', buildRange: 3}];
  const d = r.step(s).commands[0];
  let out = r.step(s, [receipt(d)]);
  assert.equal(out.commands.length, 1); assert.equal(out.commands[0].command[0], 'move');
  assert.equal(out.commands[0].auxiliary, true); assert.deepEqual(out.remainingIndices, [0]);
  for (let tick = 2; tick <= 10; tick++) {
    s.summary.stateVersion = s.slice.stateVersion = tick;
    for (const c of out.commands) if (c.auxiliary) {s.slice.units[0][2] += c.command[1] * 2; s.slice.units[0][3] += c.command[2] * 2;}
    if (Math.hypot(s.slice.units[0][2] - 2, s.slice.units[0][3] - 2) <= 3)
      s.slice.buildings = [s.slice.buildings[0], building('conveyor', 2, 2)];
    out = r.step(s);
    assert.ok(out.commands.every(c => c.command[0] === 'move'));
    if (out.status === 'succeeded') break;
  }
  assert.equal(out.status, 'succeeded');
});
test('boolean configuration outside canonical 0/1 and unknown footprint size fail closed', () => {
  assert.throws(() => lower({type: 'configure', target: {x: 1, y: 2}, config: {kind: 'scalar', type: 1, value: 2}}, catalog), /BOOLEAN/);
  assert.equal(fits(observe(snapshot()), {x: 1, y: 2}, null), false);
});

test('static obstacles without a current building row cannot be declared broken from initial terrain', () => {
  const s = snapshot(), r = make([{type: 'deconstruct', target: {x: 2, y: 2}}]);
  s.slice.tiles.find(t => t.tile.x === 2 && t.tile.y === 2).staticBlock = 'stone-wall';
  const d = r.step(s).commands[0]; r.step(s, [receipt(d)]);
  assert.deepEqual(r.step(advance(s, 2)).remainingIndices, [0]);
  assert.equal(r.step(advance(s, 3), [{...receipt(d), stateVersion: 3, status: 'succeeded', reasonCode: 'OK'}]).status, 'succeeded');
});

for (const native of ['builder-dead', 'unit-dead']) test(`delayed ${native} feedback does not strand an already-respawned builder`, () => {
  const s = snapshot(), r = make([place('conveyor', {x: 2, y: 2})]), d = r.step(s).commands[0];
  const live = advance(s, 3); live.summary.controlled = live.slice.units[0][0] = 8;
  const recovered = r.step(live, [receipt(d, native, 2)]);
  assert.equal(recovered.status, 'running');
  assert.equal(recovered.commands[0].attempt, 2);
  assert.deepEqual(recovered.remainingIndices, [0]);
  assert.deepEqual(recovered.mem.anchor, {x: 12, y: 12, core: '12,12'});
});

test('native queued break rotation sentinel is valid and stays admitted until disappearance', () => {
  const s = snapshot(); s.slice.buildings.push(building('conveyor', 2, 2));
  const r = make([{type: 'deconstruct', target: {x: 2, y: 2}}]), d = r.step(s).commands[0];
  r.step(s, [receipt(d)]);
  const queued = advance(s, 2); queued.slice.plans.push([2, 2, -1, -1]);
  assert.deepEqual(r.step(queued).remainingIndices, [0]);
  const finished = advance(s, 3); finished.slice.buildings.pop();
  assert.equal(r.step(finished).status, 'succeeded');
});

test('regional absence is unknown, not a dead builder or reason to pause admission', () => {
  const s = snapshot(); s.slice.units = [];
  const obs = observe(s); assert.equal(obs.builderKnown, false);
  const r = make([place('conveyor', {x: 2, y: 2})]);
  const out = r.step(s);
  assert.equal(out.status, 'running'); assert.equal(out.commands.length, 1);
  const full = structuredClone(s); full.context.fullUnitLayer = true;
  assert.equal(make([place('conveyor', {x: 2, y: 2})]).step(full).status, 'paused');
});

test('no-builder sentinel pauses even without an optional units layer', () => {
  const s = snapshot(); s.summary.controlled = -1; delete s.slice.units;
  const out = make([place('conveyor', {x: 2, y: 2})]).step(s);
  assert.equal(out.status, 'paused'); assert.deepEqual(out.commands, []);
});

test('deconstruction respects queued claims anywhere in the whole current footprint', () => {
  const s = snapshot(); s.slice.buildings.push(building('mechanical-drill', 2, 2));
  s.slice.plans.push([3, 3, 0, 102]);
  const r = make([{type: 'deconstruct', target: {x: 2, y: 2}}]);
  assert.deepEqual(r.step(s).commands, []);
  const clear = advance(s, 2); clear.slice.plans = [];
  assert.deepEqual(r.step(clear).commands[0].command, ['breakBlock', 2, 2]);
});

for (const replacement of [true, false]) test(`fresh destructive guard rejects ${replacement ? 'replacement friendly target' : 'revoked ruin approval'}`, () => {
  const s = snapshot(); s.slice.buildings.push(building('copper-wall', 7, 5, {team: 0}));
  s.context.recoverableRuins = ['7,5'];
  const acts = [place('copper-wall', {x: 8, y: 5}), {type: 'deconstruct', target: {x: 7, y: 5}}];
  const r = make(acts), d = r.step(s).commands[0]; r.step(s, [receipt(d)]);
  const changed = advance(s, 2); changed.slice.buildings.push(building('copper-wall', 8, 5));
  if (replacement) changed.slice.buildings[1] = building('duo', 7, 5);
  else changed.context.recoverableRuins = [];
  const out = r.step(changed);
  assert.equal(out.status, 'failed'); assert.equal(out.error, 'TARGET_CHANGED'); assert.deepEqual(out.commands, []);
});

test('destructive guard is rechecked after queue-full backoff', () => {
  const s = snapshot(); s.slice.buildings.push(building('conveyor', 2, 2)); s.context.jammedBelts = ['2,2'];
  const r = make([{type: 'deconstruct', target: {x: 2, y: 2}}]), d = r.step(s).commands[0];
  r.step(s, [receipt(d, 'queue-full')]);
  const changed = advance(s, 7); changed.slice.buildings[1] = building('duo', 2, 2);
  const out = r.step(changed); assert.equal(out.error, 'TARGET_CHANGED'); assert.deepEqual(out.commands, []);
});
