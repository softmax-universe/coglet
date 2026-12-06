import test from 'node:test';
import assert from 'node:assert/strict';
import { validateReceipt } from '../schema.mjs';
import { translate } from '../adapter.mjs';
import { config, FixtureAide, finish } from './fixture.mjs';

const change = () => ({ pos: { x: 3, y: 64, z: 0 }, from: 'minecraft:oak_log', to: 'minecraft:air' });
const progress = () => ({ changed: [change()], skipped: [], completed: 1 });
for (const status of ['failed', 'timed_out']) {
  for (const variant of ['wrong-resource', 'wrong-total', 'overflow', 'duplicates', 'missing-changed', 'missing-skipped', 'missing-completed', 'bad-position']) {
    test(`${status} collect ${variant} retains intent and never replays`, async () => {
      const io = new FixtureAide(), base = io.act.bind(io), saved = [];
      io.act = async (...args) => {
        if (args[0] !== 'fixture_collect') return base(...args);
        io.calls.push({ method: 'act', name: args[0] });
        const e = progress();
        if (variant === 'wrong-resource') e.changed[0].from = 'minecraft:dirt';
        if (variant === 'wrong-total') e.completed = 2;
        if (variant === 'overflow') { e.changed = Array.from({ length: args[1].args.count + 1 }, (_, x) => ({ ...change(), pos: { x, y: 64, z: 0 } })); e.completed = e.changed.length; }
        if (variant === 'duplicates') { e.changed.push(change()); e.completed++; }
        if (variant.startsWith('missing-')) delete e[variant.slice(8)];
        if (variant === 'bad-position') e.changed[0].pos.x = 0.5;
        return { status, code: status === 'failed' ? 'interrupted' : 'deadline', note: '', evidence: e };
      };
      const { runner, result } = await finish('gather-wood', { count: 4 }, io, { save: async s => saved.push(s) });
      assert.equal(result.unknown, true);
      assert.equal(saved.at(-1).intent.op, 'mc.collect');
      const calls = io.calls.length;
      await runner.tick();
      assert.equal(io.calls.length, calls);
    });
  }
  test(`${status} valid collect progress is accepted and fresh inventory can complete skill`, async () => {
    const io = new FixtureAide(), base = io.act.bind(io);
    io.act = async (...args) => {
      const r = await base(...args);
      return args[0] === 'fixture_collect' ? { ...r, status, code: status === 'failed' ? 'interrupted' : 'deadline' } : r;
    };
    const { result, runner } = await finish('gather-wood', { count: 1 }, io);
    assert.equal(result.done, true);
    assert.equal(runner.state.last.status, status);
    assert.equal(runner.state.intent, undefined);
  });
}

test('rejected collect cannot claim committed progress', () => {
  const intent = translate({ kind: 'collect', block: 'minecraft:oak_log', count: 2 }, config).payload;
  assert.throws(() => validateReceipt({ status: 'rejected', code: 'not_in_claim', note: '', evidence: progress() }, 'mc.collect', intent), /contradicts/);
  const empty = { status: 'failed', code: 'interrupted', note: '', evidence: {} };
  assert.equal(validateReceipt(empty, 'mc.collect', intent), empty);
});

for (const kind of ['take', 'store']) for (const variant of ['item', 'count', 'rejected']) {
  test(`non-success ${kind} ${variant} contradiction is rejected`, () => {
    const intent = translate({ kind, x: 2, y: 64, z: 0, item: 'minecraft:oak_log', count: 2 }, config).payload;
    const r = { status: variant === 'rejected' ? 'rejected' : 'failed', code: variant === 'rejected' ? 'no_item' : 'interrupted', note: '', evidence: { item: 'minecraft:oak_log', count: 1, held: null } };
    if (variant === 'item') r.evidence.item = 'minecraft:dirt';
    if (variant === 'count') r.evidence.count = 3;
    assert.throws(() => validateReceipt(r, `mc.${kind}`, intent), /contradicts/);
  });
}
for (const kind of ['dig', 'place']) test(`non-success ${kind} cannot claim a committed primitive mutation`, () => {
  const intent = translate({ kind, x: 3, y: 64, z: 0, ...(kind === 'place' ? { block: 'minecraft:dirt' } : {}) }, config).payload;
  assert.throws(() => validateReceipt({ status: 'failed', code: 'interrupted', note: '', evidence: { changed: [change()], held: null } }, `mc.${kind}`, intent), /contradicts/);
});
