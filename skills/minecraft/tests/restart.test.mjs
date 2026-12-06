import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { MinecraftRunner } from '../runner.mjs';
import { runPolicy, atomicJSON } from '../policy.mjs';
import { FixtureAide, config, source, destination } from './fixture.mjs';
async function setup(t) {
  const dir = await mkdtemp(join(tmpdir(), 'minecraft-restart-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const dataDir = join(dir, 'data'), taskFile = join(dir, 'command.json');
  await mkdir(join(dataDir, 'tasks'), { recursive: true });
  return { dataDir, taskFile, io: new FixtureAide(), config: { ...config, intervalMs: 1 }, once: true };
}

test('restart supersession durably retires a prior haul even after confirmed take, so old ID cannot later store', async t => {
  const opts = await setup(t);
  const original = { id: 'prior-haul', skill: 'haul', params: { item: 'minecraft:oak_log', count: 3, source, destination } };
  const path = join(opts.dataDir, 'tasks', `${original.id}.json`);
  const runner = new MinecraftRunner({ io: opts.io, config: opts.config, task: original, save: s => atomicJSON(path, s) });
  for (let i = 0; i < 4; i++) await runner.tick();
  assert.equal(runner.state.mem.stage, 'destination');
  assert.equal(runner.state.mem.carry, 3);
  await atomicJSON(join(opts.dataDir, 'current.json'), { id: original.id });
  await writeFile(opts.taskFile, JSON.stringify({ id: 'replacement', skill: 'go-to', params: { player: config.owner } }));
  assert.equal((await runPolicy(opts)).done, true);
  assert.equal(JSON.parse(await readFile(path)).status, 'superseded');
  const before = opts.io.calls.filter(c => c.method === 'act').length;
  await writeFile(opts.taskFile, JSON.stringify(original));
  assert.equal((await runPolicy(opts)).status, 'superseded');
  assert.equal(opts.io.calls.filter(c => c.method === 'act').length, before);
  assert.equal(opts.io.calls.filter(c => c.method === 'act' && c.name === 'fixture_store').length, 0);
});

test('task ID current has its own checkpoint and cannot overwrite current.json pointer on restart', async t => {
  const opts = await setup(t);
  await writeFile(opts.taskFile, JSON.stringify({ id: 'current', skill: 'unstick', params: {} }));
  assert.equal((await runPolicy(opts)).done, true);
  assert.deepEqual(JSON.parse(await readFile(join(opts.dataDir, 'current.json'))), { id: 'current' });
  assert.equal(JSON.parse(await readFile(join(opts.dataDir, 'tasks', 'current.json'))).status, 'done');
  const count = opts.io.calls.filter(c => c.method === 'act').length;
  assert.equal((await runPolicy(opts)).done, true);
  assert.equal(opts.io.calls.filter(c => c.method === 'act').length, count);
});
