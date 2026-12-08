import test from 'node:test';
import assert from 'node:assert/strict';
import { validate, validateContract } from '../schema.mjs';
import { normalize } from '../adapter.mjs';
import { FixtureAide, config } from './fixture.mjs';

// Synthetic wire fixture matching CraftMax ce200287 HelperBodies.state():
// roster() maps UUIDs through playerId(); epoch() returns a UUID string.
const delegate = `p_${'a'.repeat(64)}`;
const epoch = '1e027a96-d7ad-4f80-bc46-12ef19578465';
function state(owner) {
  const value = new FixtureAide().state();
  value.data.owner = { online: true, away_work: 'off', ...owner };
  return value;
}
const check = value => validateContract(value, 'events/mc.state.json');

test('mc.state accepts the Paper delegation roster and string epoch through normalization', () => {
  const value = state({ delegates: [delegate], delegation_epoch: epoch });
  assert.equal(check(value), value);
  assert.doesNotThrow(() => normalize(value, {}, config));
});

test('mc.state keeps delegation optional for legacy producers and accepts empty rosters', () => {
  for (const owner of [{ online: false }, { delegates: [] }, { delegation_epoch: epoch }]) {
    assert.doesNotThrow(() => check(state(owner)));
  }
});

test('mc.state accepts exact roster, player ID, and epoch length limits', () => {
  const delegates = Array.from({ length: 32 }, (_, i) => `p_${String(i).padStart(70, 'a')}`);
  for (const delegation_epoch of ['x', 'x'.repeat(128)]) {
    assert.doesNotThrow(() => check(state({ delegates, delegation_epoch })));
  }
});

for (const [label, delegates, error] of [
  ['not an array', delegate, /\$\.data\.owner\.delegates: expected array/],
  ['duplicate player IDs', [delegate, delegate], /\$\.data\.owner\.delegates: duplicate array item/],
  ['too many players', Array.from({ length: 33 }, (_, i) => `p_${i}`), /invalid array length/],
  ['raw UUID', [epoch], /delegates\[0\]: invalid string/],
  ['empty player ID', ['p_'], /delegates\[0\]: invalid string/],
  ['too long player ID', [`p_${'a'.repeat(71)}`], /delegates\[0\]: invalid string/],
  ['object entry', [{ player: delegate }], /delegates\[0\]: expected string/],
  ['numeric entry', [1], /delegates\[0\]: expected string/],
]) test(`mc.state rejects malformed delegates: ${label}`, () => {
  assert.throws(() => check(state({ delegates, delegation_epoch: epoch })), error);
});

for (const delegation_epoch of [0, -1, null, '', 'x'.repeat(129)]) {
  test(`mc.state rejects malformed delegation_epoch: ${JSON.stringify(delegation_epoch)}`, () => {
    assert.throws(() => check(state({ delegates: [], delegation_epoch })), /\$\.data\.owner\.delegation_epoch:/);
  });
}

test('mc.state still rejects unknown owner fields and requires online', () => {
  assert.throws(() => check(state({ delegates: [delegate], delegation_epoch: epoch, invented: true })), /\$\.data\.owner: unexpected invented/);
  const value = state({ delegates: [], delegation_epoch: epoch });
  delete value.data.owner.online;
  assert.throws(() => check(value), /\$\.data\.owner: missing online/);
});

test('uniqueItems and const/enum share JSON Schema structural and numeric equality', () => {
  const schema = { type: 'array', uniqueItems: true };
  const nullProto = Object.assign(Object.create(null), { a: 0, b: 2 });
  for (const items of [
    [1, 1],
    JSON.parse('[0, -0]'),
    [[1], [1]],
    [{ a: 1, b: 2 }, { b: 2, a: 1 }],
    JSON.parse('[{"slot":0},{"slot":-0}]'),
    [nullProto, { b: 2, a: -0 }],
  ]) {
    assert.throws(() => validate(items, schema), /duplicate array item/);
  }
  assert.doesNotThrow(() => validate([1, '1', { a: 1 }, { a: 2 }], schema));
  assert.doesNotThrow(() => validate([1, 1], { type: 'array', uniqueItems: false }));
  assert.doesNotThrow(() => validate({ b: -0, a: 1 }, { type: 'object', const: { a: 1, b: 0 } }));
  assert.doesNotThrow(() => validate({ b: 2, a: 1 }, { type: 'object', enum: [{ a: 1, b: 2 }] }));
});
