import test from 'node:test';
import assert from 'node:assert/strict';
import { MinecraftRunner } from '../runner.mjs';
import { skillAvailability } from '../capabilities.mjs';
import { skillRequest } from '../skill-recall.js';
import { validateOptionalReceipt } from '../survival-contract.mjs';
import { SurvivalAide, fullConfig } from './survival-fixture.mjs';
const make = (io, skill, params = {}) => new MinecraftRunner({ io, config: fullConfig, task: { id: 'review-regression', skill, params } });
async function finish(r) { for (let i = 0; i < 100; i++) { const out = await r.tick(); if (out.status !== 'running') return out; } throw new Error('did not terminate'); }
for (const status of ['done', 'failed', 'timed_out']) for (const op of ['mc.smelt', 'mc.harvest']) test(`${status} ${op} wrong output retains custody without further dispatch`, async () => {
  const io = new SurvivalAide(); io.items['minecraft:stone_pickaxe'] = 1; io.items['minecraft:raw_iron'] = 3;
  io.failures.push({ status, code: op.slice(3), note: '', evidence: { item: 'minecraft:diamond', count: 3 } });
  const r = op === 'mc.smelt' ? make(io, 'mine-iron', { count: 3, smelt: true }) : make(io, 'get-food', { count: 3 });
  assert.equal((await r.tick()).status, 'outcome_unknown');
  assert.equal(r.state.intent.op, op);
  const count = io.calls.filter(c => c.method === 'act').length; await r.tick();
  const restored = new MinecraftRunner({ io, config: fullConfig, task: r.task, snapshot: r.state }); await restored.tick();
  assert.equal(io.calls.filter(c => c.method === 'act').length, count);
});
for (const status of ['done', 'failed', 'timed_out']) test(`valid partial ${status} smelt has recipe-bound evidence`, () => {
  const r = { status, code: 'smelt', note: '', evidence: { item: 'minecraft:iron_ingot', count: 2 } };
  assert.equal(validateOptionalReceipt(r, 'mc.smelt', { args: { item: 'minecraft:raw_iron', count: 3 } }), r);
});
test('bed appearing cannot bypass a nested rejected blueprint terminal receipt', async () => {
  const io = new SurvivalAide(); io.food = 20;
  io.failures.push({ status: 'rejected', code: 'not_in_claim', note: 'blueprint denied', evidence: {} });
  const r = make(io, 'prepare-for-night', { x: 20, y: 64, z: 20 });
  await r.tick(); assert.ok(r.state.mem.shelter.build._tag);
  io.blocks.set('3,64,0', 'minecraft:red_bed');
  assert.match((await finish(r)).failed, /not_in_claim/);
  assert.deepEqual(io.calls.filter(c => c.method === 'act').map(c => c.name), ['fixture_blueprint']);
  assert.equal(r.state.mem.shelter.build._tag, undefined);
});
for (const species of ['spider', 'cave_spider']) test(`conditionally hostile ${species} is not attacked without aggression evidence`, async () => {
  const io = new SurvivalAide(); io.mobs = [{ kind: `minecraft:${species}`, pos: { x: 5, y: 64, z: 0 } }];
  const pull = io.pull.bind(io); io.pull = async (...a) => { const v = await pull(...a); if (a[0] === fullConfig.survival) { v.daylight = true; v.light = 15; } return v; };
  assert.equal((await finish(make(io, 'fight-hostile'))).status, 'done');
  const guard = make(io, 'guard-friend', { player: 'p_owner' }); await guard.tick();
  assert.equal(io.calls.filter(c => c.name === 'fixture_attack').length, 0);
});
for (const log of ['stripped_oak_log', 'stripped_spruce_log', 'stripped_crimson_stem', 'stripped_warped_stem']) test(`${log} maps to an existing plank recipe`, async () => {
  const io = new SurvivalAide(); io.items = { [`minecraft:${log}`]: 16 };
  assert.equal((await finish(make(io, 'craft-tools', { kinds: ['pickaxe'] }))).status, 'done');
  const requests = io.calls.filter(c => c.name === 'fixture_craft').map(c => c.payload.args.item);
  assert.ok(requests.includes(`minecraft:${log.replace(/^stripped_/, '').replace(/_(log|stem)$/, '_planks')}`));
  assert.ok(requests.every(k => !k.includes('stripped_')));
});
test('simulator refuses unknown crafting recipes rather than fabricating inventory', async () => {
  const io = new SurvivalAide();
  const r = await io.act('fixture_craft', { body: fullConfig.body, deadline_s: 60, args: { item: 'minecraft:stripped_oak_planks', count: 2 } }, fullConfig.app);
  assert.equal(r.status, 'rejected'); assert.equal(io.items['minecraft:stripped_oak_planks'], undefined);
});
for (const crop of ['wheat', 'potato', 'beetroot', 'carrot']) test(`harvest ${crop} counts requested ingredient gain`, async () => {
  const io = new SurvivalAide(); io.items[`minecraft:${crop}`] = 3;
  assert.equal((await finish(make(io, 'get-food', { crop: `minecraft:${crop}`, count: 4 }))).status, 'done');
  assert.equal(io.items[`minecraft:${crop}`], 7);
  assert.equal(io.calls.filter(c => c.name === 'fixture_harvest').length, 1);
});
test('recall also gates the original seven entries and parameter-dependent stop/fetch variants', () => {
  const io = new SurvivalAide(), config = structuredClone(fullConfig);
  delete config.operations['mc.goto']; io.reg.apps[0].actuators = io.reg.apps[0].actuators.filter(c => c.name !== 'fixture_goto');
  assert.equal(skillAvailability('go-to', { registry: io.reg, config }).supported, false);
  assert.equal(skillRequest('go to 1 64 1', { requester: config.owner, owner: config.owner, registry: io.reg, config }), null);
  assert.equal(skillAvailability('unknown', { registry: io.reg, config }).supported, false);
  const only = structuredClone(fullConfig); only.operations = { 'mc.stop': 'fixture_stop', 'mc.take': 'fixture_take', 'mc.goto': 'fixture_goto' };
  assert.equal(skillAvailability('follow-friend', { registry: io.reg, config: only, params: { stop: true } }).supported, true);
  assert.equal(skillAvailability('follow-friend', { registry: io.reg, config: only }).supported, false);
  // Use an unmodified connected registry for the fetch profile.
  const clean = new SurvivalAide();
  assert.equal(skillAvailability('scout-stash', { registry: clean.reg, config: only, params: { mode: 'fetch' } }).supported, true);
  assert.equal(skillAvailability('scout-stash', { registry: clean.reg, config: only, params: { mode: 'stash' } }).supported, false);
});
