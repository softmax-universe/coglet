import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, mkdir, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, delimiter } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { AideCLI } from '../aide-cli.mjs';
import { runPolicy, atomicJSON } from '../policy.mjs';
import { config, FixtureAide } from './fixture.mjs';
import { fullConfig } from './survival-fixture.mjs';
const exec = promisify(execFile);
const fake = fileURLToPath(new URL('./fake-aide.mjs', import.meta.url));
const policy = fileURLToPath(new URL('../policy.mjs', import.meta.url));
async function sandbox(t) {
  const dir = await mkdtemp(join(tmpdir(), 'minecraft-policy-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return dir;
}
async function setupCLI(t, task) {
  const dir = await sandbox(t), data = join(dir, 'data');
  await mkdir(data); await symlink(fake, join(dir, 'aide'));
  await writeFile(join(dir, 'config.json'), JSON.stringify({ ...config, intervalMs: 1 }));
  await writeFile(join(dir, 'task.json'), JSON.stringify(task));
  const env = { ...process.env, PATH: dir + delimiter + process.env.PATH, MC_FIXTURE_WORLD: join(dir, 'world.json'), MC_FIXTURE_TRACE: join(dir, 'trace.jsonl'), MC_FIXTURE_CHECKPOINT: join(data, 'tasks', `${task.id}.json`) };
  const args = [policy, '--config', join(dir, 'config.json'), '--task', join(dir, 'task.json'), '--data', data, '--once'];
  return { dir, data, env, args };
}

test('actual daemon entrypoint runs subscribe/pull/act/chat via spawned aide CLI, checkpoint precedes act, completed IDs never replay', async t => {
  const setup = await setupCLI(t, { id: 'cli', text: 'gather wood 4', requester: config.owner });
  const first = await exec(process.execPath, setup.args, { env: setup.env, timeout: 30000 });
  assert.equal(JSON.parse(first.stdout).done, true);
  const trace = (await readFile(join(setup.dir, 'trace.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.deepEqual(new Set(trace.map(t => t.verb)), new Set(['registry', 'subscribe', 'pull', 'act', 'chat']));
  const mutations = trace.filter(t => t.verb === 'act');
  assert.equal(mutations.length, 1);
  assert.equal(mutations[0].args[1], '-');
  assert.equal(mutations[0].payload.body, config.body);
  assert.equal((await exec(process.execPath, setup.args, { env: setup.env, timeout: 30000 })).stderr, '');
  const after = (await readFile(join(setup.dir, 'trace.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.equal(after.filter(t => t.verb === 'act').length, 1);
  assert.equal(JSON.parse(await readFile(join(setup.data, 'tasks', 'cli.json'))).status, 'done');
});

test('survival phrase runs through actual daemon, fresh optional sensor and terminal act CLI', async t => {
  const setup = await setupCLI(t, { id: 'survival-cli', text: 'eat', requester: config.owner });
  await writeFile(join(setup.dir, 'config.json'), JSON.stringify({ ...fullConfig, intervalMs: 1 }));
  const env = { ...setup.env, MC_FIXTURE_SURVIVAL: 'yes' };
  const first = await exec(process.execPath, setup.args, { env, timeout: 30000 });
  assert.equal(JSON.parse(first.stdout).done, true);
  const trace = (await readFile(join(setup.dir, 'trace.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.ok(trace.some(c => c.verb === 'pull' && c.args[0] === 'fixture_survival'));
  const acts = trace.filter(c => c.verb === 'act');
  assert.equal(acts.length, 1); assert.equal(acts[0].args[0], 'fixture_eat');
  assert.deepEqual(acts[0].payload.args, { item: 'minecraft:bread' });
  assert.equal(JSON.parse(await readFile(join(setup.dir, 'world.json'))).food, 16);
  await exec(process.execPath, setup.args, { env, timeout: 30000 });
  const after = (await readFile(join(setup.dir, 'trace.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.equal(after.filter(c => c.verb === 'act').length, 1);
});

test('lost CLI receipt persists unknown outcome and blocks even a different task after restart', async t => {
  const setup = await setupCLI(t, { id: 'unknown', skill: 'go-to', params: { player: config.owner } });
  await assert.rejects(exec(process.execPath, setup.args, { env: { ...setup.env, MC_FIXTURE_ACT_ERROR: 'yes' }, timeout: 30000 }), /outcome unknown/);
  assert.equal(JSON.parse(await readFile(join(setup.data, 'tasks', 'unknown.json'))).status, 'outcome_unknown');
  await writeFile(join(setup.dir, 'task.json'), JSON.stringify({ id: 'newtask', skill: 'unstick', params: {} }));
  await assert.rejects(exec(process.execPath, setup.args, { env: setup.env, timeout: 30000 }), /outcome unknown/);
  const trace = (await readFile(join(setup.dir, 'trace.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.equal(trace.filter(t => t.verb === 'act').length, 1);
});

test('CLI uses literal arguments and stdin JSON, never shell interpretation', async t => {
  const dir = await sandbox(t), trace = join(dir, 'trace.jsonl');
  const old = process.env.MC_FIXTURE_TRACE; process.env.MC_FIXTURE_TRACE = trace;
  t.after(() => { if (old === undefined) delete process.env.MC_FIXTURE_TRACE; else process.env.MC_FIXTURE_TRACE = old; });
  const cli = new AideCLI({ binary: fake });
  const text = 'literal $(touch /not-permitted) ; echo $AIDE_TOKEN';
  assert.equal(await cli.chat(text), 'Sent.');
  const call = JSON.parse((await readFile(trace, 'utf8')).trim());
  assert.deepEqual(call.args, ['--', text]);
});

test('daemon prevents duplicate ownership and rejects command mutation under reused ID', async t => {
  const dir = await sandbox(t), dataDir = join(dir, 'data'), taskFile = join(dir, 'task.json');
  await mkdir(dataDir); await writeFile(join(dataDir, 'policy.lock'), 'another owner');
  await assert.rejects(runPolicy({ io: new FixtureAide(), config, taskFile, dataDir, once: true }), /EEXIST/);
  await rm(join(dataDir, 'policy.lock'));
  await writeFile(taskFile, JSON.stringify({ id: 'same', skill: 'go-to', params: { player: config.owner } }));
  const io = new FixtureAide();
  io.beforeAct = async () => writeFile(taskFile, JSON.stringify({ id: 'same', skill: 'unstick', params: {} }));
  await assert.rejects(runPolicy({ io, config: { ...config, intervalMs: 1 }, taskFile, dataDir, once: true }), /IDs are immutable/);
  assert.equal(io.subscriptionClosed, true);
});

test('daemon cleanup closes subscription on malformed sensor line', async t => {
  const dir = await sandbox(t), taskFile = join(dir, 'task.json');
  await writeFile(taskFile, JSON.stringify({ id: 'bad', skill: 'unstick' }));
  const io = new FixtureAide();
  io.subscribe = (_name, _app, _state, error) => { error(new Error('invalid subscription')); return () => { io.subscriptionClosed = true; }; };
  await assert.rejects(runPolicy({ io, config, taskFile, dataDir: join(dir, 'data'), once: true }), /invalid subscription/);
  assert.equal(io.subscriptionClosed, true);
  assert.equal(io.calls.filter(c => c.method === 'act').length, 0);
});

test('interrupted persisted intent blocks daemon before starting a subscription', async t => {
  const dir = await sandbox(t), dataDir = join(dir, 'data'); await mkdir(join(dataDir, 'tasks'), { recursive: true });
  await atomicJSON(join(dataDir, 'current.json'), { id: 'prior' });
  await atomicJSON(join(dataDir, 'tasks', 'prior.json'), { status: 'in_flight' });
  await assert.rejects(runPolicy({ io: new FixtureAide(), config, taskFile: join(dir, 'unused'), dataDir, once: true }), /outcome unknown/);
});
