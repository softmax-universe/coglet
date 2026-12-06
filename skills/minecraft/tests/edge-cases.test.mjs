import test from 'node:test';
import assert from 'node:assert/strict';
import { MinecraftRunner } from '../runner.mjs';
import { validate } from '../schema.mjs';
import { FixtureAide, config, finish } from './fixture.mjs';

test('shelter default site is selected only from witnessed empty cells', async () => {
  const io = new FixtureAide();
  for (let x = 1; x < 5; x++) for (let y = 64; y < 68; y++) for (let z = 0; z < 4; z++) io.blocks.set(`${x},${y},${z}`, 'minecraft:air');
  const { result } = await finish('build-shelter', {}, io);
  assert.equal(result.done, true, result.failed);
  assert.equal(io.calls.find(c => c.method === 'act').payload.args.x, 1);
});

test('shelter gathers missing material and uses exact shell size, not coworld dimensions', async () => {
  const io = new FixtureAide(); io.items['minecraft:dirt'] = 0;
  for (let x = 20; x < 76; x++) io.blocks.set(`${x},64,0`, 'minecraft:dirt');
  const { result } = await finish('build-shelter', { x: 4, y: 64, z: 4 }, io);
  assert.equal(result.done, true, result.failed);
  const calls = io.calls.filter(c => c.method === 'act');
  assert.deepEqual(calls.map(c => c.name), ['fixture_collect', 'fixture_blueprint']);
  assert.equal(calls[0].payload.args.count, 56);
  assert.deepEqual(calls[1].payload.args.size, { x: 4, y: 4, z: 4 });
});

test('no-progress collect terminates instead of collecting forever', async () => {
  const io = new FixtureAide();
  io.failures.push({ status: 'done', code: 'collected', note: 'visible snapshot exhausted', evidence: { changed: [], skipped: [], completed: 0 } });
  const { result } = await finish('gather-wood', { count: 4 }, io);
  assert.match(result.failed, /shortfall/);
  assert.equal(io.calls.filter(c => c.method === 'act').length, 1);
});

test('all skill failures preserve failure status and never report done', async () => {
  for (const [skill, params] of [
    ['go-to', { player: config.owner }], ['follow-friend', { player: config.owner, seconds: 1 }],
    ['unstick', {}], ['gather-wood', { count: 1 }], ['build-shelter', { x: 4, y: 64, z: 4 }],
    ['scout-stash', { mode: 'fetch', item: 'minecraft:oak_log' }],
    ['haul', { item: 'minecraft:oak_log', count: 1, source: { x: 2, y: 64, z: 0 }, destination: { x: 10, y: 64, z: 0 } }],
  ]) {
    const io = new FixtureAide(); io.failures.push({ status: 'rejected', code: 'switched_off', note: 'owner disabled body', evidence: {} });
    const { result } = await finish(skill, params, io);
    assert.match(result.failed, /switched_off/, skill);
    assert.equal(result.done, false);
    assert.equal(io.calls.filter(c => c.method === 'act').length, 1);
  }
});

test('a checkpoint cannot resume under another helper/owner/app mapping', async () => {
  const io = new FixtureAide(), task = { id: 'bound', skill: 'go-to', params: { player: config.owner } };
  const runner = new MinecraftRunner({ io, config, task });
  for (const changed of [{ ...config, body: 'h_other' }, { ...config, owner: 'p_other' }, { ...config, app: 'other-app' }]) {
    assert.throws(() => new MinecraftRunner({ io, config: changed, task, snapshot: runner.state }), /binding changed/);
  }
});

test('unsupported keywords and refs under negative/losing branches fail closed', () => {
  for (const schema of [
    { not: { format: 'email' } },
    { anyOf: [{ type: 'string' }, { not: { unknownAssertion: true } }] },
    { not: { $ref: 'https://example.invalid/schema' } },
    { $defs: { bad: { format: 'email' } }, not: { $ref: '#/$defs/bad' } },
    { $ref: '#' },
  ]) assert.throws(() => validate('hello', schema));
});

test('without optional query sensor, ordinary state observations still drive completion', async () => {
  const cfg = structuredClone(config); delete cfg.query;
  const { result, io } = await finish('gather-wood', { count: 2 }, new FixtureAide(), { config: cfg });
  assert.equal(result.done, true);
  assert.equal(io.calls.filter(c => c.method === 'pull' && c.name === config.query).length, 0);
});
