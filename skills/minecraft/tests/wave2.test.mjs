import test from 'node:test';
import assert from 'node:assert/strict';
import { MinecraftRunner } from '../runner.mjs';
import { skills, loadPhraseIndex } from '../library.mjs';
import { skillRequest } from '../skill-recall.js';
import { availableSkills, skillAvailability, wave2Requirements } from '../capabilities.mjs';
import { FixtureAide, config as minimalConfig } from './fixture.mjs';
import { SurvivalAide, fullConfig } from './survival-fixture.mjs';
import { OPTIONAL_OPERATIONS, optionalArgs } from '../survival-contract.mjs';
import { translate } from '../adapter.mjs';
const names = Object.keys(wave2Requirements);
const mob = (kind = 'zombie', x = 5) => ({ kind: `minecraft:${kind}`, pos: { x, y: 64, z: 0 } });
async function run(skill, params = {}, io = new SurvivalAide(), config = fullConfig, limit = 200) {
  const runner = new MinecraftRunner({ io, config: structuredClone(config), task: { id: 'wave2', skill, params } });
  for (let i = 0; i < limit; i++) { const result = await runner.tick(); if (result.status !== 'running') return { result, runner, io }; }
  throw new Error(`nonterminating ${skill}: ${JSON.stringify(runner.state)}`);
}
const scenarios = {
  'craft-tools': { params: { tier: 'wooden' }, check: io => assert.equal(io.items['minecraft:wooden_sword'], 1) },
  'mine-stone': { params: { count: 8 }, check: io => assert.equal(io.items['minecraft:cobblestone'], 72) },
  'mine-iron': { params: { count: 3, smelt: true }, check: io => assert.equal(io.items['minecraft:iron_ingot'], 3) },
  'mine-down-safely': { params: { y: 12 }, check: io => assert.equal(io.position.y, 12) },
  delve: { params: { count: 2 }, check: io => assert.equal(io.items['minecraft:diamond'], 2) },
  'tech-tree': { params: { goal: 'diamond_pickaxe' }, check: io => assert.equal(io.items['minecraft:diamond_pickaxe'], 1) },
  'prepare-for-night': { setup: io => io.blocks.set('3,64,0', 'minecraft:red_bed'), check: io => assert.equal(io.slept, true) },
  'eat-when-hungry': { check: io => assert.equal(io.food, 16) },
  'get-food': { params: { count: 4 }, check: io => assert.equal(io.items['minecraft:carrot'], 4) },
  'fight-hostile': { setup: io => io.mobs = [mob()], check: io => assert.equal(io.mobs.length, 0) },
  'flee-and-return': { check: io => assert.deepEqual(io.position, { x: 0, y: 64, z: 0 }) },
  'guard-friend': { params: { stop: true }, check: io => assert.ok(io.calls.some(c => c.name === 'fixture_stop')) },
  seal_lava: { setup: io => { io.blocks.set('4,64,0', 'minecraft:lava'); io.blocks.set('4,65,0', 'minecraft:air'); }, check: io => assert.equal(io.blocks.get('4,65,0'), 'minecraft:cobblestone') },
};
test('library has exactly 20 strategies and all 13 Wave 2 source phrase headers', () => {
  assert.equal(Object.keys(skills).length, 20); assert.equal(names.length, 13);
  for (const name of names) assert.ok(loadPhraseIndex().some(e => e.skill === name), name);
});
for (const name of names) {
  test(`${name}: deterministic full-survival scenario reaches evidenced completion`, async () => {
    const io = new SurvivalAide(), s = scenarios[name]; s.setup?.(io);
    const { result } = await run(name, s.params, io);
    assert.equal(result.status, 'done', JSON.stringify(result)); s.check(io);
  });
  test(`${name}: minimal-helper capability profile is gated or uses only supported base acts`, async () => {
    const io = new FixtureAide();
    const availability = skillAvailability(name, { registry: io.reg, config: minimalConfig });
    if (availability.supported) {
      assert.ok(['flee-and-return', 'seal_lava'].includes(name));
      assert.equal((await run(name, {}, io, minimalConfig)).result.status, 'done');
    } else {
      const { result } = await run(name, {}, io, minimalConfig);
      assert.equal(result.status, 'failed'); assert.match(result.failed, /unsupported skill/);
      assert.equal(io.calls.filter(c => c.method === 'act').length, 0);
    }
  });
}
for (const name of names) test(`${name}: known rejected act never reports success`, async () => {
  const io = new SurvivalAide(), s = scenarios[name]; s.setup?.(io);
  io.failures.push({ status: 'rejected', code: 'unsupported', note: 'simulated failure', evidence: {} });
  const { result } = await run(name, s.params, io);
  assert.equal(result.status, 'failed', JSON.stringify(result));
});
test('full 20 unlock from capabilities, not player kind; minimal player stays gated', () => {
  const io = new SurvivalAide();
  assert.equal(availableSkills(Object.keys(skills), { registry: io.reg, config: fullConfig }).length, 20);
  delete io.reg.apps[0].kind;
  assert.equal(availableSkills(Object.keys(skills), { registry: io.reg, config: fullConfig }).length, 20);
  const min = new FixtureAide(); min.reg.apps[0].kind = 'player';
  assert.equal(skillAvailability('fight-hostile', { registry: min.reg, config: minimalConfig }).supported, false);
});
test('recall all Wave 2 commands with full profile; hides unsupported minimal commands', () => {
  const full = new SurvivalAide(), min = new FixtureAide();
  const phrases = ['craft tools', 'mine stone', 'mine iron', 'dig down', 'delve', 'tech tree', 'prepare for night', 'eat', 'get food', 'fight', 'flee', 'guard me', 'seal the lava'];
  for (let i = 0; i < names.length; i++) {
    const context = { requester: 'p_owner', owner: 'p_owner', registry: full.reg, config: fullConfig };
    const found = skillRequest(phrases[i], context); assert.equal(found?.skill, names[i], phrases[i]);
    if (!skillAvailability(names[i], { registry: min.reg, config: minimalConfig }).supported) assert.equal(skillRequest(phrases[i], { ...context, registry: min.reg, config: minimalConfig }), null);
    assert.equal(skillRequest(phrases[i], { ...context, requester: 'p_other' }), null);
  }
  assert.deepEqual(skillRequest('make a stone pickaxe', { owner: 'p_owner', requester: 'p_owner' }), { skill: 'tech-tree', params: { goal: 'stone_pickaxe' } });
  assert.deepEqual(skillRequest('seal the water', { owner: 'p_owner', requester: 'p_owner' })?.params, { liquid: 'water' });
});
test('every optional verb translates explicit bounded namespaced params without npm', () => {
  const samples = { craft: { item: 'minecraft:stick', count: 4 }, smelt: { item: 'minecraft:raw_iron', count: 3 }, torch: { x: 0, y: 64, z: 0 }, harvest: { crop: 'minecraft:carrot', count: 4 }, till_sow: { x: 0, y: 64, z: 0, seed: 'minecraft:wheat_seeds' }, explore: { goal: 'descend', y: 12, distance: 8 }, attack: { mob: 'minecraft:zombie' }, eat: { item: 'minecraft:bread' }, sleep: { x: 0, y: 64, z: 0 } };
  assert.equal(OPTIONAL_OPERATIONS.length, 9);
  for (const [kind,args] of Object.entries(samples)) {
    assert.deepEqual(translate({ kind, ...args, timeout: 30 }, fullConfig).payload.args, args);
    assert.throws(() => translate({ kind, ...args, invented: true }, fullConfig), /unsupported/);
    assert.throws(() => translate({ kind, ...args, timeout: 61 }, fullConfig), /range/);
  }
});
test('optional receipt loss persists unknown intent and restart never replays', async () => {
  const io = new SurvivalAide(); io.failures.push(new Error('lost terminal receipt'));
  const { result, runner } = await run('eat-when-hungry', {}, io);
  assert.equal(result.status, 'outcome_unknown'); assert.equal(runner.state.intent.op, 'mc.eat');
  const restored = new MinecraftRunner({ io, config: fullConfig, task: runner.task, snapshot: runner.state });
  const count = io.calls.length; await restored.tick(); assert.equal(io.calls.length, count);
});
test('contradictory craft receipt holds custody; no receipt-based inventory fabrication', async () => {
  const io = new SurvivalAide(); io.failures.push({ status: 'done', code: 'crafted', note: '', evidence: { item: 'minecraft:dirt', count: 64 } });
  assert.equal((await run('craft-tools', { kinds: ['pickaxe'] }, io)).result.status, 'outcome_unknown');
});
test('capability is rechecked after observe before side effect', async () => {
  const io = new SurvivalAide(), pull = io.pull.bind(io);
  io.pull = async (...args) => { const out = await pull(...args); if (args[0] === fullConfig.survival) io.reg.apps[0].actuators = io.reg.apps[0].actuators.filter(a => a.name !== 'fixture_eat'); return out; };
  assert.equal((await run('eat-when-hungry', {}, io)).result.status, 'failed');
  assert.equal(io.calls.filter(c => c.method === 'act').length, 0);
});
test('fight and guard never attack players, pets, passive or neutral creatures', async () => {
  for (const kind of ['player', 'wolf', 'cat', 'villager', 'iron_golem', 'cow', 'enderman', 'piglin']) {
    const io = new SurvivalAide(); io.mobs = [mob(kind)];
    assert.equal((await run('fight-hostile', {}, io)).result.status, 'done');
    assert.equal(io.calls.filter(c => c.method === 'act').length, 0);
  }
});
test('danger stops descent and iron mining before mutation', async () => {
  for (const skill of ['mine-down-safely', 'mine-iron', 'tech-tree']) {
    const io = new SurvivalAide(); io.hp = 4;
    assert.equal((await run(skill, {}, io)).result.status, 'failed');
    assert.equal(io.calls.filter(c => c.method === 'act').length, 0);
  }
});
test('sowing and cooking use only declared variants', async () => {
  const io = new SurvivalAide(); io.items['minecraft:wheat_seeds'] = 3;
  for (let x = 1; x <= 3; x++) { io.blocks.set(`${x},63,0`, 'minecraft:dirt'); io.blocks.set(`${x},64,0`, 'minecraft:air'); }
  assert.equal((await run('get-food', { how: 'sow', count: 3 }, io)).result.status, 'done'); assert.equal(io.planted, 3);
  const cook = new SurvivalAide(); cook.items['minecraft:beef'] = 4;
  assert.equal((await run('get-food', { how: 'cook', count: 4 }, cook)).result.status, 'done'); assert.equal(cook.items['minecraft:cooked_beef'], 4);
});
test('guard attacks near owner, follows, and stop consumes its own receipt', async () => {
  const io = new SurvivalAide(); io.mobs = [mob()];
  const runner = new MinecraftRunner({ io, config: fullConfig, task: { id: 'guard', skill: 'guard-friend', params: { player: 'p_owner' } } });
  for (let i = 0; i < 4; i++) await runner.tick();
  assert.ok(io.calls.some(c => c.name === 'fixture_attack')); assert.ok(io.calls.some(c => c.name === 'fixture_follow')); assert.equal(runner.state.status, 'running');
});

test('mine count gains versus explicit totals and zero-progress exhaustion are distinct', async () => {
  const full = new SurvivalAide(); full.items['minecraft:stone_pickaxe'] = 1;
  assert.equal((await run('mine-stone', { total: 64 }, full)).result.status, 'done');
  assert.equal(full.calls.filter(c => c.method === 'act').length, 0);
  const io = new SurvivalAide(); io.items['minecraft:stone_pickaxe'] = 1;
  const act = io.act.bind(io);
  io.act = async (name, ...args) => name === 'fixture_collect' ? { status: 'done', code: 'collected', note: '', evidence: { changed: [], skipped: [], completed: 0 } } : act(name, ...args);
  assert.match((await run('mine-stone', {}, io)).result.failed, /no_progress/);
});
test('craft prerequisites build tools from logs rather than fabricated inventory', async () => {
  const io = new SurvivalAide(); io.items = { 'minecraft:oak_log': 16 };
  assert.equal((await run('craft-tools', { kinds: ['pickaxe'] }, io)).result.status, 'done');
  const made = io.calls.filter(c => c.name === 'fixture_craft').map(c => c.payload.args.item);
  for (const item of ['oak_planks', 'stick', 'crafting_table', 'wooden_pickaxe']) assert.ok(made.includes(`minecraft:${item}`), item);
  assert.ok(io.items['minecraft:oak_log'] < 16);
});
test('safe descent refuses liquids and wrong-body survival observations', async () => {
  const io = new SurvivalAide(); io.blocks.set('0,63,0', 'minecraft:lava');
  assert.match((await run('mine-down-safely', {}, io)).result.failed, /liquid/);
  assert.equal(io.calls.filter(c => c.method === 'act').length, 0);
  const other = new SurvivalAide(), pull = other.pull.bind(other);
  other.pull = async (...a) => a[0] === 'fixture_survival' ? { body: 'h_other', food: 1 } : pull(...a);
  assert.match((await run('eat-when-hungry', {}, other)).result.failed, /another body/);
});
test('seal_lava refuses unknown air, unsafe footing, no blocks and truncated coverage', async () => {
  for (const failure of ['unknown', 'close', 'empty', 'truncated']) {
    const io = new SurvivalAide(); scenarios.seal_lava.setup(io);
    if (failure === 'unknown') io.blocks.delete('4,65,0');
    if (failure === 'close') io.position.x = 4;
    if (failure === 'empty') io.items['minecraft:cobblestone'] = 0;
    if (failure === 'truncated') { const state = io.state.bind(io); io.state = () => { const s = state(); s.data.truncated = true; return s; }; io.blocks.set('4,65,0', 'minecraft:cobblestone'); }
    assert.equal((await run('seal_lava', {}, io)).result.status, 'failed', failure);
    assert.equal(io.calls.filter(c => c.method === 'act').length, 0, failure);
  }
});
test('attack adapter refuses arbitrary namespaced player/pet/passive targets', () => {
  for (const mob of ['minecraft:player', 'minecraft:wolf', 'minecraft:villager', 'mod:hostile']) assert.throws(() => translate({ kind: 'attack', mob }, fullConfig));
});
