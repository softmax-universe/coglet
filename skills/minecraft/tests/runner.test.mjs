import test from 'node:test';
import assert from 'node:assert/strict';
import { MinecraftRunner } from '../runner.mjs';
import { normalize, translate, registration, checkConfig } from '../adapter.mjs';
import { contract, validateContract, validateReceipt } from '../schema.mjs';
import { FixtureAide, config, source, destination, finish } from './fixture.mjs';
const acts = io => io.calls.filter(c => c.method === 'act');
const fail = (code = 'no_path') => ({ status: 'failed', code, note: 'fixture failure', evidence: {} });

for (const [skill, params] of [
  ['gather-wood', { count: 4 }], ['go-to', { x: 5, y: 64, z: -2 }],
  ['go-to', { player: 'p_owner' }], ['follow-friend', { player: 'p_owner', seconds: 90 }],
  ['follow-friend', { stop: true }], ['unstick', {}],
  ['build-shelter', { x: 4, y: 64, z: 4 }],
  ['scout-stash', { mode: 'stash', item: 'minecraft:oak_log', count: 2 }],
  ['scout-stash', { mode: 'fetch', item: 'minecraft:oak_log', count: 3, chest: source }],
  ['haul', { source, destination, item: 'minecraft:oak_log', count: 70 }],
]) test(`${skill} completes through the same AIDE runner: ${JSON.stringify(params)}`, async () => {
  const { result, io } = await finish(skill, params);
  assert.equal(result.done, true, JSON.stringify(result));
  assert.ok(acts(io).length);
  for (const call of acts(io)) {
    assert.equal(call.app, config.app);
    const op = Object.keys(config.operations).find(op => config.operations[op] === call.name);
    validateContract(call.payload, `ops/${op}.json`);
  }
  if (skill === 'follow-friend' && params.seconds === 90) assert.deepEqual(acts(io).map(c => c.payload.args.seconds), [60, 30]);
});

test('normalize sums multi-stack inventories, keeps namespaces and relative positions, not invented game facts', () => {
  const io = new FixtureAide();
  io.items['minecraft:oak_log'] = 70;
  const state = io.state();
  const obs = normalize(state, {}, { ...config, task: { id: 'a', params: { count: 4 } } });
  assert.equal(obs.items['minecraft:oak_log'], 70);
  assert.equal(obs.near.find(b => b.name === 'minecraft:chest').dx, 2);
  assert.equal(obs.entities[0].isOwner, true);
  assert.equal(obs.time, null);
  assert.equal(obs.own.yaw, undefined);
  assert.equal(obs.own.food, undefined);
  assert.equal(obs.owner.away_work, 'off');
  assert.equal(obs.task.params.count, 4);
  assert.equal(obs.bodyTask, null);
  state.body = 'h_someone_else';
  assert.throws(() => normalize(state, {}, config), /another body/);
});

test('all optional actuator mappings preserve exact schema shapes; no gentle drop or coordinate rounding', () => {
  const specs = [
    { kind: 'dig', x: 1, y: 64, z: 0, expectedBlock: 'minecraft:stone' },
    { kind: 'place', x: 1, y: 64, z: 0, block: 'minecraft:dirt' },
    { kind: 'collect', block: 'minecraft:oak_log', count: 3 },
    { kind: 'blueprint', x: 1, y: 64, z: 0, shape: 'hut', block: 'minecraft:dirt', size: { x: 4, y: 4, z: 4 } },
    { kind: 'pickup' }, { kind: 'stop' },
    { kind: 'take', ...source, item: 'minecraft:oak_log', count: 3 },
    { kind: 'store', ...source, item: 'minecraft:oak_log', count: 3 },
  ];
  for (const spec of specs) assert.equal(translate(spec, config).op, `mc.${spec.kind}`);
  for (const spec of [{ kind: 'goto', x: 0.5, y: 64, z: 1 }, { kind: 'goto', player: 'Alice' }, { kind: 'goto', player: 'p_owner', gentle: true }, { kind: 'craft', item: 'minecraft:chest' }, { kind: 'follow', player: 'p_owner', dist: 3, seconds: 120 }, { kind: 'collect', block: 'logs', count: 1 }]) assert.throws(() => translate(spec, config));
});

test('unstick recovers from known failed receipts with fresh directional acts, never repeated pending tags', async () => {
  const io = new FixtureAide(); io.failures.push(fail(), fail());
  const { result } = await finish('unstick', {}, io);
  assert.equal(result.done, true);
  assert.equal(acts(io).length, 3);
  assert.deepEqual(acts(io).map(c => c.payload.args), [{ x: 6, y: 64, z: 0, r: 2 }, { x: 0, y: 64, z: 6, r: 2 }, { x: -6, y: 64, z: 0, r: 2 }]);
});

test('gather wood relocates once after known failed collect and then completes', async () => {
  const io = new FixtureAide(); io.failures.push(fail());
  const { result } = await finish('gather-wood', { count: 4 }, io);
  assert.equal(result.done, true);
  assert.deepEqual(acts(io).map(a => a.name), ['fixture_collect', 'fixture_goto', 'fixture_collect']);
});

test('failed navigation in chest errands recovers; failed transfer is not replayed', async () => {
  const io = new FixtureAide(); io.failures.push(fail());
  const success = await finish('scout-stash', { mode: 'fetch', item: 'minecraft:oak_log', count: 3 }, io);
  assert.equal(success.result.done, true);
  const other = new FixtureAide(); other.failures.push(null, fail('interrupted'));
  const failure = await finish('scout-stash', { mode: 'fetch', item: 'minecraft:oak_log', count: 3 }, other);
  assert.match(failure.result.failed, /interrupted/);
  assert.equal(acts(other).filter(a => a.name === 'fixture_take').length, 1);
});

test('haul accounts for actual partial take/store receipts, not requested totals', async () => {
  const io = new FixtureAide(); io.transferLimit = 3;
  const { result, runner } = await finish('haul', { source, destination, item: 'minecraft:oak_log', count: 8 }, io);
  assert.equal(result.done, true);
  assert.equal(runner.state.mem.delivered, 8);
  assert.equal(io.chests.get('10,64,0')['minecraft:oak_log'], 8);
  assert.equal(io.chests.get('2,64,0')['minecraft:oak_log'], 72);
});

test('build does not invent build_sites query or assume invisible terrain is air', async () => {
  const { result, io } = await finish('build-shelter');
  assert.match(result.failed, /no_visible_site/);
  assert.equal(acts(io).length, 0);
  assert.ok(io.calls.filter(c => c.name === config.query).every(c => ['inventory', 'nearest_blocks', 'entities'].includes(c.payload.args.what)));
});

test('partial composite completion is not a successful shelter', async () => {
  const io = new FixtureAide();
  const skipped = [];
  for (let x = 4; x < 8; x++) for (let y = 64; y < 68; y++) for (let z = 4; z < 8; z++) {
    if (x === 4 || x === 7 || y === 64 || y === 67 || z === 4 || z === 7) skipped.push({ pos: { x, y, z }, code: 'not_in_claim' });
  }
  io.failures.push({ status: 'done', code: 'blueprint_built', note: 'claim shortfall', evidence: { changed: [], skipped, completed: 0 } });
  const { result } = await finish('build-shelter', { x: 4, y: 64, z: 4 }, io);
  assert.match(result.failed, /shortfall/);
});

for (const mutation of [
  io => { io.reg.apps[0].connected = false; },
  io => { io.reg.apps[0].actuators = []; },
  io => { io.reg.apps[0].unchecked = [{ kind: 'actuator', name: 'fixture_goto' }]; },
  io => { io.reg.apps[0].actuators.find(a => a.name === 'fixture_goto').args.properties.body = { const: 'h_wrong' }; },
  io => { io.reg.apps.push(structuredClone(io.reg.apps[0])); },
]) test(`capability gating refuses before mutation: ${mutation.toString()}`, async () => {
  const io = new FixtureAide(); mutation(io);
  const { result } = await finish('go-to', { x: 5, y: 64, z: 0 }, io);
  assert.ok(result.failed);
  assert.equal(acts(io).length, 0);
});

test('registration refresh catches capability removal after observations', async () => {
  const io = new FixtureAide(), base = io.registry.bind(io); let n = 0;
  io.registry = async () => { if (++n === 2) io.reg.apps[0].actuators = []; return base(); };
  const { result } = await finish('go-to', { player: 'p_owner' }, io);
  assert.ok(result.failed); assert.equal(acts(io).length, 0);
});

test('transport timeout, malformed and wrong-operation receipts enter durable unknown hold without replay', async () => {
  for (const scenario of ['timeout', 'malformed', 'wrong-op']) {
    const io = new FixtureAide();
    if (scenario === 'timeout') io.failures.push(new Error('timeout: response lost'));
    else io.act = async () => { io.calls.push({ method: 'act' }); return scenario === 'malformed' ? null : { status: 'done', code: 'stopped', note: '', evidence: { cancelled: null } }; };
    const saved = [];
    const task = { id: 'test', skill: 'go-to', params: { player: 'p_owner' } };
    const runner = new MinecraftRunner({ io, config, task, save: async s => saved.push(s) });
    assert.equal((await runner.tick()).unknown, true);
    assert.equal(saved[0].status, 'in_flight');
    assert.equal(saved.at(-1).status, 'outcome_unknown');
    await runner.tick();
    const restored = new MinecraftRunner({ io, config, task, snapshot: saved[0] });
    assert.equal((await restored.tick()).unknown, true);
    assert.equal(acts(io).length, 1);
  }
});

test('no effect occurs when pre-dispatch checkpoint fails', async () => {
  const io = new FixtureAide(); let n = 0;
  const { result } = await finish('go-to', { player: 'p_owner' }, io, { save: async () => { if (++n === 1) throw new Error('disk full'); } });
  assert.equal(result.unknown, true);
  assert.equal(acts(io).length, 0);
});

test('body busy and query mismatch cannot produce an act', async () => {
  const io = new FixtureAide(); io.bodyTask = 'someone-elses-act';
  assert.match((await finish('unstick', {}, io)).result.failed, /body busy/);
  assert.equal(acts(io).length, 0);
  const bad = new FixtureAide(), pull = bad.pull.bind(bad);
  bad.pull = async (...args) => args[0] === config.query ? { status: 'done', code: 'queried', note: '', evidence: { what: 'entities', entities: [] } } : pull(...args);
  assert.match((await finish('unstick', {}, bad)).result.failed, /different question/);
  assert.equal(acts(bad).length, 0);
});

test('negative schema fixtures and dotted AIDE names fail closed', () => {
  assert.throws(() => checkConfig({ ...config, state: 'mc.state' }));
  assert.throws(() => registration({ apps: [] }, config));
  assert.throws(() => validateReceipt({ status: 'done', code: 'no_path', note: '', evidence: {} }, 'mc.goto'));
  const state = new FixtureAide().state(); state.data.inventory[0].count = 0;
  assert.throws(() => validateContract(state, 'events/mc.state.json'));
  assert.ok(contract('index.json'));
});
