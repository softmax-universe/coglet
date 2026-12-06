import test from 'node:test';
import assert from 'node:assert/strict';
import { FixtureAide, finish, source, destination } from './fixture.mjs';

for (const status of ['failed', 'timed_out']) for (const kind of ['take', 'store']) {
  function fixture() {
    const io = new FixtureAide(), base = io.act.bind(io);
    io.act = async (...args) => {
      const r = await base(...args);
      return args[0] === `fixture_${kind}` ? { ...r, status, code: status === 'failed' ? 'interrupted' : 'deadline' } : r;
    };
    return io;
  }
  test(`haul accounts committed ${status} ${kind} without retry`, async () => {
    const io = fixture();
    const { result, runner } = await finish('haul', { source, destination, item: 'minecraft:oak_log', count: 2 }, io);
    assert.equal(result.status, 'failed');
    assert.match(result.failed, kind === 'take' ? /0 delivered, 2 in transit/ : /2 delivered, 0 in transit/);
    assert.equal(runner.state.mem.delivered, kind === 'take' ? 0 : 2);
    assert.equal(runner.state.mem.carry, kind === 'take' ? 2 : 0);
    const before = io.calls.length;
    await runner.tick();
    assert.equal(io.calls.length, before);
    assert.equal(io.calls.filter(c => c.method === 'act' && c.name === `fixture_${kind}`).length, 1);
  });
  test(`scout-stash accounts committed ${status} ${kind} without retry`, async () => {
    const io = fixture();
    const { result, runner } = await finish('scout-stash', { mode: kind === 'take' ? 'fetch' : 'stash', item: 'minecraft:oak_log', count: 2 }, io);
    assert.equal(result.status, 'failed');
    assert.match(result.failed, /2 confirmed moved/);
    assert.equal(runner.state.mem.moved, 2);
    const before = io.calls.length;
    await runner.tick();
    assert.equal(io.calls.length, before);
  });
}
