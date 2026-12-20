import test from 'node:test';
import assert from 'node:assert/strict';
import {observe, footprint, key, directions, lower} from '../_toolbox.mjs';
import extraction from '../skills/bootstrap-extraction.mjs';
import {route} from '../skills/route-conveyor-belt.mjs';
import defense from '../skills/build-defense-perimeter.mjs';
import ammo from '../skills/supply-turret-ammo.mjs';
import repair from '../skills/repair-damaged-base.mjs';
import power from '../skills/advance-power-and-silicon.mjs';
import {recall, phraseIndex} from '../skill-recall.mjs';
import {Runner} from '../runner.mjs';
import {snapshot, building, advance, receipt} from './fixtures.mjs';

function uniqueFootprints(obs, acts) {
  const used = new Set();
  for (const a of acts.filter(a => a.type === 'place')) {
    lower(a, obs.catalog);
    const size = obs.catalog.contentBlocks.find(b => b.name === a.block).size;
    for (const p of footprint(a.target, size)) {
      assert.ok(!used.has(key(p)), `overlap at ${key(p)}`); used.add(key(p));
    }
  }
}
function follows(acts, start, target) {
  const belts = new Map(acts.filter(a => a.block === 'conveyor').map(a => [key(a.target), a]));
  const goals = new Set(footprint(target, target.size).map(key));
  let p = start; const visited = new Set();
  while (belts.has(key(p))) {
    assert.ok(!visited.has(key(p)), 'self-blocking belt loop'); visited.add(key(p));
    const a = belts.get(key(p)), [dx, dy] = directions[a.rotation]; p = {x: p.x + dx, y: p.y + dy};
  }
  assert.ok(goals.has(key(p)), `belt dead end ${key(p)}`);
}
test('phrase comments deterministically recall required voice/chat orders, preserve repair memory', () => {
  const cases = [['mine copper to core', 'bootstrap-extraction'], ['wall off the north', 'build-defense-perimeter'],
    ['ammo the scatters', 'supply-turret-ammo'], ['fix broken belts', 'repair-damaged-base'], ['set up silicon', 'advance-power-and-silicon']];
  for (const [text, name] of cases) {
    assert.equal(recall(`Please, ${text}!`).name, name);
    assert.equal(recall(text).name, recall(text).name);
  }
  assert.equal(recall('mine copper to core').mem.item, 'copper');
  assert.equal(recall('wall off the north').mem.direction, 'north');
  assert.equal(recall('ammo the scatters').mem.turret, 'scatter');
  assert.deepEqual(recall('fix broken belts', {blueprint: [1]}).mem.blueprint, [1]);
  assert.equal(recall('unknown command'), null); assert.equal(recall('xmine copper to corex'), null);
  assert.ok(phraseIndex.length >= cases.length);
});
test('bootstrap selects nearest copper/lead/coal, reserves full drill footprints and routes into core', () => {
  const obs = observe(snapshot()), output = extraction(obs);
  const drills = output.act.filter(a => a.block === 'mechanical-drill');
  assert.equal(drills.length, 3); uniqueFootprints(obs, output.act);
  for (const drill of drills) {
    const cells = new Set(footprint(drill.target, 2).map(key));
    const starts = output.act.filter(a => a.block === 'conveyor' &&
      directions.some(([dx, dy]) => cells.has(key({x: a.target.x + dx, y: a.target.y + dy}))));
    assert.ok(starts.length > 0);
    for (const start of starts) follows(output.act, start.target, obs.core);
  }
  assert.deepEqual(extraction(obs), output);
});
test('A* detours terrain/structures, avoids unknown tiles, and crosses perpendicular belts with junctions', () => {
  const s = snapshot(); s.slice.buildings = [building('core-shard', 8, 2), building('mechanical-drill', 1, 2)];
  for (const t of s.slice.tiles) if (t.tile.x === 4 && t.tile.y !== 2) t.staticBlock = 'stone-wall';
  s.slice.buildings.push(building('conveyor', 4, 2, {rotation: 1}));
  const obs = observe(s), acts = route(obs, obs.buildings[1], obs.core);
  assert.ok(acts.some(a => a.block === 'junction' && key(a.target) === '4,2'));
  assert.equal(new Set(acts.map(a => key(a.target))).size, acts.length);
  assert.ok(acts.every(a => !obs.blocked.has(key(a.target))));
  assert.deepEqual(route({...obs, ground: new Set()}, obs.buildings[1], obs.core), []);
});
test('defense responds to direction/air threats, preserves lanes, and records wave deadline', () => {
  const s = snapshot(); s.context = {waveCountdown: 40, flyingUnits: ['flare']};
  s.slice.units.push([99, 'flare', 12, 30, 0, 50, 2, -1, -1, 0, 0, 2, 0, -1]);
  const obs = observe(s), out = defense(obs, {direction: 'north'});
  assert.ok(out.act.some(a => a.block === 'scatter'));
  assert.ok(out.act.filter(a => a.block === 'copper-wall').every(a => a.target.y > obs.core.y));
  assert.equal(out.mem.deadlineTick, 41); uniqueFootprints(obs, out.act);
  assert.equal(out.act.filter(a => a.block === 'copper-wall' && a.target.x === obs.core.x + 3).length, 0);
});
test('ammo routes correct drill output to scatter; core fallback uses configured unloader, not fake core dumping', () => {
  const s = snapshot(); s.slice.buildings.push(building('scatter', 24, 12), building('mechanical-drill', 20, 4));
  s.context.outputItems = {'20,4': 'lead'};
  let obs = observe(s), out = ammo(obs, {turret: 'scatter'});
  assert.ok(out.act.some(a => a.block === 'conveyor')); assert.ok(!out.act.some(a => a.block === 'unloader'));
  delete s.context.outputItems;
  obs = observe(s); out = ammo(obs, {turret: 'scatter'});
  assert.ok(out.act.some(a => a.block === 'unloader'));
  assert.ok(out.act.some(a => a.type === 'configure' && a.config.type === 2 && a.config.value === 1));
  uniqueFootprints(obs, out.act);
});
test('explicit jam recovery and breached-wall-before-drill/belt repair; neutral ruin break is guarded', () => {
  const s = snapshot(); s.slice.buildings.push(building('conveyor', 3, 5), building('copper-wall', 7, 5, {team: 0}));
  s.context.jammedBelts = ['3,5']; s.context.recoverableRuins = ['7,5'];
  const obs = observe(s);
  assert.deepEqual(ammo(obs).act.map(a => a.type), ['deconstruct', 'place']);
  const blueprint = [{type: 'place', block: 'conveyor', target: {x: 4, y: 5}, rotation: 0},
    {type: 'place', block: 'copper-wall', target: {x: 8, y: 5}, rotation: 0}];
  const out = repair(obs, {blueprint});
  assert.equal(out.act[0].block, 'copper-wall'); assert.equal(out.act[1].block, 'conveyor');
  assert.ok(out.act.some(a => a.type === 'deconstruct' && key(a.target) === '7,5'));
  s.context.recoverableRuins = [];
  assert.ok(!repair(observe(s), {blueprint}).act.some(a => a.type === 'deconstruct'));
});
test('damaged structures use powered mender placement, never destructive fake healing', () => {
  const s = snapshot(); s.slice.buildings.push(building('copper-wall', 4, 5, {health: 20}));
  s.context = {maxHealth: {'copper-wall': 100}, poweredTiles: ['4,4']};
  const out = repair(observe(s)); assert.deepEqual(out.act.map(a => a.block), ['mender']);
});
test('power/silicon requires stable observed copper/lead income, coal/sand feeds and node coverage', () => {
  const s = snapshot();
  assert.deepEqual(power(observe(s)).act, []);
  s.context = {productionRates: {copper: {value: 1, unit: 'item/tick'}, lead: {value: 1, unit: 'item/tick'}},
    outputItems: {'3,3': 'coal', '22,22': 'sand'}};
  s.slice.buildings.push(building('mechanical-drill', 3, 3), building('mechanical-drill', 22, 22));
  const obs = observe(s), out = power(obs);
  for (const name of ['combustion-generator', 'graphite-press', 'silicon-smelter', 'power-node'])
    assert.ok(out.act.some(a => a.block === name), `missing ${name}`);
  assert.ok(out.act.some(a => a.config?.kind === 'points'));
  uniqueFootprints(obs, out.act); assert.deepEqual(power(obs), out);
});
test('recall -> runner -> multi-tick synthetic extraction completes every intent without admission loss', () => {
  const hit = recall('mine copper to core'), r = new Runner(hit.skill, {planId: 'extract', streamId: 'synthetic', mem: hit.mem});
  let s = snapshot(), out = r.step(s), completed = 0, ticks = 0;
  while (out.status !== 'succeeded' && ticks++ < 128) {
    const d = out.commands[0]; assert.ok(d, 'one ready action each completed synthetic tick');
    assert.equal(r.step(s, [receipt(d)]).remainingIndices.includes(d.index), true);
    s = advance(s, s.summary.stateVersion + 1);
    const a = d.intent;
    s.slice.buildings.push(building(a.block, a.target.x, a.target.y, {rotation: a.rotation}));
    out = r.step(s); completed += out.results.filter(x => x.status === 'succeeded').length;
  }
  assert.equal(out.status, 'succeeded'); assert.ok(completed > 2); assert.deepEqual(out.remainingIndices, []);
});
