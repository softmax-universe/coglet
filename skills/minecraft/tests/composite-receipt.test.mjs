import test from 'node:test';
import assert from 'node:assert/strict';
import { validateReceipt } from '../schema.mjs';
import { translate } from '../adapter.mjs';
import { config, FixtureAide, finish } from './fixture.mjs';
for (const variant of ['wrong-material', 'outside-region', 'duplicate-cells', 'wrong-total', 'omitted-cell']) {
  test(`contradictory blueprint ${variant} holds outcome unknown before clearing intent`, async () => {
    const io = new FixtureAide(), base = io.act.bind(io);
    io.act = async (...args) => {
      const r = await base(...args);
      if (args[0] === 'fixture_blueprint') {
        if (variant === 'wrong-material') r.evidence.changed[0].to = 'minecraft:stone';
        if (variant === 'outside-region') r.evidence.changed[0].pos.x = 100;
        if (variant === 'duplicate-cells') r.evidence.changed[1] = structuredClone(r.evidence.changed[0]);
        if (variant === 'wrong-total') r.evidence.completed--;
        if (variant === 'omitted-cell') { r.evidence.changed.pop(); r.evidence.completed--; }
      }
      return r;
    };
    const { result, runner } = await finish('build-shelter', { x: 4, y: 64, z: 4 }, io);
    assert.equal(result.unknown, true);
    assert.equal(result.done, false);
    assert.equal(runner.state.intent.op, 'mc.blueprint');
  });
}

test('primitive/collect receipt evidence must prove requested cells, resources and actual mutation count', () => {
  const place = translate({ kind: 'place', x: 4, y: 64, z: 4, block: 'minecraft:dirt' }, config).payload;
  const change = { pos: { x: 4, y: 64, z: 4 }, from: 'minecraft:air', to: 'minecraft:dirt' };
  const good = { status: 'done', code: 'placed', note: '', evidence: { changed: [change], held: null } };
  assert.equal(validateReceipt(good, 'mc.place', place), good);
  const wrong = structuredClone(good); wrong.evidence.changed[0].pos.x = 5;
  assert.throws(() => validateReceipt(wrong, 'mc.place', place), /contradicts/);
  const collect = translate({ kind: 'collect', block: 'minecraft:oak_log', count: 1 }, config).payload;
  const bad = { status: 'done', code: 'collected', note: '', evidence: { changed: [{ ...change, from: 'minecraft:dirt', to: 'minecraft:air' }], skipped: [], completed: 1 } };
  assert.throws(() => validateReceipt(bad, 'mc.collect', collect), /contradicts/);
});

test('composite endpoint, envelope and dimensional runtime bounds are checked before dispatch', () => {
  for (const spec of [
    { kind: 'blueprint', x: 30000000, y: 64, z: 0, shape: 'hut', block: 'minecraft:dirt', size: { x: 4, y: 4, z: 4 } },
    { kind: 'blueprint', x: 0, y: 64, z: 0, shape: 'floor', block: 'minecraft:dirt', size: { x: 2, y: 2, z: 2 } },
    { kind: 'fill_area', x: 0, y: 0, z: 0, x2: 100, y2: 100, z2: 100, block: 'minecraft:dirt' },
  ]) assert.throws(() => translate(spec, config));
});

test('coordinate arrival outside requested radius cannot release intent', async () => {
  const io = new FixtureAide();
  io.failures.push({ status: 'done', code: 'arrived', note: '', evidence: { pos: { x: 100, y: 64, z: 100 } } });
  const { result, runner } = await finish('go-to', { x: 4, y: 64, z: 4 }, io);
  assert.equal(result.unknown, true);
  assert.equal(runner.state.intent.op, 'mc.goto');
});
