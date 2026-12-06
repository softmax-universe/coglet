import test from 'node:test';
import assert from 'node:assert/strict';
import { FixtureAide, finish } from './fixture.mjs';
for (const mode of ['fetch', 'stash']) for (const contradiction of ['item', 'count']) {
  test(`${mode} ${contradiction} contradiction retains durable intent in unknown hold`, async () => {
    const io = new FixtureAide(), base = io.act.bind(io), saved = [];
    const transfer = mode === 'fetch' ? 'fixture_take' : 'fixture_store';
    io.act = async (name, payload, app) => {
      const receipt = await base(name, payload, app);
      if (name === transfer) {
        if (contradiction === 'item') receipt.evidence.item = 'minecraft:dirt';
        else receipt.evidence.count = payload.args.count + 1;
      }
      return receipt;
    };
    const { result, runner } = await finish('scout-stash', { mode, item: 'minecraft:oak_log', count: 2 }, io, { save: async s => saved.push(s) });
    assert.equal(result.unknown, true);
    assert.equal(result.failed, undefined);
    assert.equal(saved.at(-1).status, 'outcome_unknown');
    assert.equal(saved.at(-1).intent.name, transfer);
    assert.equal(saved.at(-1).intent.payload.args.item, 'minecraft:oak_log');
    assert.equal(saved.at(-1).intent.payload.args.count, 2);
    const before = io.calls.filter(c => c.method === 'act').length;
    await runner.tick();
    assert.equal(io.calls.filter(c => c.method === 'act').length, before);
    assert.equal(io.calls.filter(c => c.method === 'act' && c.name === transfer).length, 1);
  });
}
