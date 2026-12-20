import test from 'node:test';
import assert from 'node:assert/strict';
import {observe, lower, footprint, key, fits} from '../_toolbox.mjs';
import {snapshot, catalog, building} from './fixtures.mjs';

test('fresh contract summary/slice normalization preserves unknown metrics, ID catalog and queue rows', () => {
  const s = snapshot(); s.slice.plans.push([2, 3, 0, 101]);
  s.slice.buildings.push(building('mechanical-drill', 4, 5));
  const obs = observe(s);
  assert.equal(obs.coreItems.copper, 200); assert.equal(obs.coreItems.graphite, 100);
  assert.equal(obs.powerBalance, null); assert.equal(obs.waveCountdown, null);
  assert.equal(obs.occupancy.get('5,6').name, 'mechanical-drill');
  assert.deepEqual(obs.plans, [[2, 3, 0, 101]]);
  assert.equal(obs.ores.get('coal').length, 4);
  assert.deepEqual(footprint({x: 4, y: 5}, 2), [{x: 4, y: 5}, {x: 5, y: 5}, {x: 4, y: 6}, {x: 5, y: 6}]);
});
test('native Evaluation full observation with run-length initial terrain', () => {
  const s = snapshot();
  const raw = {tick: 3, team: 1, controlled: 7, inventory: [50, 30], buildings: s.slice.buildings,
    units: s.slice.units, plans: [], catalog, map: {width: 4, height: 4, palette: ['stone:ore-copper:air'], runs: [16, 0]}};
  const obs = observe(raw);
  assert.equal(obs.stateVersion, 3); assert.equal(obs.ground.size, 16); assert.equal(obs.coreItems.lead, 30);
  assert.equal(obs.ores.get('copper').length, 16);
  assert.throws(() => observe({...raw, map: {...raw.map, runs: [15, 0]}}), /TERRAIN/);
});
test('unknown and lite layers cannot fake deconstruction or a safe placement', () => {
  const s = snapshot(); delete s.slice.buildings;
  assert.throws(() => observe(s), /FULL_SNAPSHOT/);
  const partial = snapshot(); delete partial.slice.tiles;
  assert.equal(fits(observe(partial), {x: 1, y: 1}), false);
  assert.throws(() => observe({...snapshot(), kind: 'world-diff'}), /FULL_SNAPSHOT/);
  const drift = snapshot(); drift.slice.stateVersion = 2;
  assert.throws(() => observe(drift), /STATE_VERSION/);
});
test('selected derived metrics and damaged structure data remain explicit', () => {
  const s = snapshot(); s.context = {powerBalance: {value: -3, unit: 'native'}, waveCountdown: 60, maxHealth: {'core-shard': 1000}};
  const obs = observe(s);
  assert.equal(obs.powerBalance.value, -3); assert.equal(obs.waveCountdown, 60); assert.equal(obs.damaged.length, 1);
});
test('terrain and complete building footprints prevent collision; initial static walls stay conservative', () => {
  const s = snapshot(); s.slice.tiles.find(t => key(t.tile) === '4,4').staticBlock = 'stone-wall';
  const obs = observe(s);
  assert.equal(fits(obs, {x: 4, y: 4}), false); assert.equal(fits(obs, {x: 11, y: 11}), false);
  assert.equal(fits(obs, {x: 31, y: 31}, 2), false);
});
test('explicit action lowering uses native ID, signed rotate, move vectors and mine coordinates', () => {
  assert.deepEqual(lower({type: 'place', block: 'conveyor', target: {x: 1, y: 2}, rotation: 3}, catalog), ['buildBlock', 102, 1, 2, 3]);
  assert.deepEqual(lower({type: 'deconstruct', target: {x: 1, y: 2}}, catalog), ['breakBlock', 1, 2]);
  assert.deepEqual(lower({type: 'rotate', target: {x: 1, y: 2}, rotation: -1}, catalog), ['rotate', 1, 2, -1]);
  assert.deepEqual(lower({type: 'move', dx: 0.5, dy: -1}, catalog), ['move', 0.5, -1]);
  assert.deepEqual(lower({type: 'mine', target: {x: 1, y: 2}}, catalog), ['mine', 1, 2]);
  for (const act of [{type: 'place', block: 'conveyor', target: {x: 1, y: 2}},
    {type: 'place', block: 'invented', target: {x: 1, y: 2}, rotation: 0},
    {type: 'rotate', target: {x: 1, y: 2}, rotation: 2}, {type: 'move', dx: Infinity, dy: 0}])
    assert.throws(() => lower(act, catalog));
});
test('all native configure carriers, parity, scalar namespace and bounded arrays/text', () => {
  const configs = [
    [{kind: 'scalar', type: 2, value: 1}, ['configure', 1, 2, 2, 1]],
    [{kind: 'point', dx: -1, dy: 3}, ['configurePoint', 1, 2, -1, 3]],
    [{kind: 'text', value: 'message'}, ['configureText', 1, 2, 'message']],
    [{kind: 'reset'}, ['configureReset', 1, 2]],
    [{kind: 'points', value: [1, 2, 3, 4]}, ['configurePoints', 1, 2, [1, 2, 3, 4]]],
    [{kind: 'bytes', value: [0, 255]}, ['configureBytes', 1, 2, [0, 255]]],
  ];
  for (const [config, expected] of configs) assert.deepEqual(lower({type: 'configure', target: {x: 1, y: 2}, config}, catalog), expected);
  for (const config of [{kind: 'points', value: [1]}, {kind: 'bytes', value: [256]},
    {kind: 'bytes', value: Array(1025).fill(0)}, {kind: 'scalar', type: 6, value: 1}, {arbitrary: true}])
    assert.throws(() => lower({type: 'configure', target: {x: 1, y: 2}, config}, catalog));
});
test('processor mlog 4096 boundary is conservative across UTF-8 and UTF-16; text is never evaluated', () => {
  const act = {type: 'set_processor_code', target: {x: 1, y: 2}, code: 'x'.repeat(4096)};
  assert.equal(lower(act, catalog)[3].length, 4096);
  assert.throws(() => lower({...act, code: 'x'.repeat(4097)}, catalog), /TEXT_LIMIT/);
  assert.throws(() => lower({...act, code: '🌍'.repeat(1025)}, catalog), /TEXT_LIMIT/);
  assert.deepEqual(lower({...act, code: 'print "hello"; end'}, catalog), ['configureCode', 1, 2, 'print "hello"; end']);
});
