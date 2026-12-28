import test from 'node:test';
import assert from 'node:assert/strict';
import {appendCapturedTail, LOG_WINDOW} from '../live_logic.js';

const hex = text => Buffer.from(text).toString('hex');

test('2-, 3- and 4-byte UTF-8 characters survive every read boundary', () => {
  for (const character of ['é', '☃', '😀']) {
    const bytes = Buffer.from(character);
    for (let split = 1; split < bytes.length; split++) {
      let state = appendCapturedTail(undefined, hex('before ') + bytes.subarray(0, split).toString('hex'), String(7 + split));
      assert.equal(state.text, 'before ');
      // Empty EOF reads neither flush nor discard a partial character.
      state = appendCapturedTail(state, '', state.offset);
      state = appendCapturedTail(state, bytes.subarray(split).toString('hex') + hex(' after'), '100');
      assert.equal(state.text, `before ${character} after`);
      assert.equal(state.offset, '100');
    }
    let state;
    for (let i = 0; i < bytes.length; i++) state = appendCapturedTail(state, bytes.subarray(i, i + 1).toString('hex'), String(i + 1));
    assert.equal(state.text, character);
  }
});

test('captured targets have independent decoders and deletion resets session state', () => {
  const targets = new Map();
  targets.set('a', appendCapturedTail(undefined, 'e2', '1'));
  targets.set('b', appendCapturedTail(undefined, 'f09f', '2'));
  targets.set('a', appendCapturedTail(targets.get('a'), '9883', '3'));
  targets.set('b', appendCapturedTail(targets.get('b'), '9880', '4'));
  assert.equal(targets.get('a').text, '☃');
  assert.equal(targets.get('b').text, '😀');
  targets.set('a', appendCapturedTail(targets.get('a'), 'c3', '4'));
  targets.delete('a'); // target removal or failed read
  targets.set('a', appendCapturedTail(targets.get('a'), 'a9', '1'));
  assert.equal(targets.get('a').text, '�');
  targets.set('b', appendCapturedTail(targets.get('b'), 'e2', '5'));
  targets.clear(); // producer session change, offline switch or live failure
  targets.set('b', appendCapturedTail(targets.get('b'), '9883', '2'));
  assert.equal(targets.get('b').text, '��');
});

test('bounded text retention does not discard partial bytes or byte cursors', () => {
  let state = appendCapturedTail(undefined, hex('x'.repeat(65533)) + 'f09f98', '18446744073709551614');
  assert.equal(state.text, 'x'.repeat(LOG_WINDOW));
  assert.equal(state.offset, '18446744073709551614');
  state = appendCapturedTail(state, '80', '18446744073709551615');
  assert.equal(state.text, 'x'.repeat(LOG_WINDOW - 2) + '😀');
  assert.equal(state.offset, '18446744073709551615');
  for (let i = 0; i < 10; i++) state = appendCapturedTail(state, hex('z'.repeat(65536)) + 'e2', '100');
  assert.equal(state.text.length, LOG_WINDOW);
  state = appendCapturedTail(state, '9883', '102');
  assert.ok(state.text.endsWith('☃'));
  assert.equal(state.text.length, LOG_WINDOW);
});

test('genuinely invalid UTF-8 keeps standard replacement behavior', () => {
  let state = appendCapturedTail(undefined, 'ff80c0afeda080f4908080', '12');
  assert.equal(state.text, new TextDecoder().decode(Buffer.from('ff80c0afeda080f4908080', 'hex')));
  state = appendCapturedTail(state, 'e2', '13');
  state = appendCapturedTail(state, hex('ok'), '15');
  assert.ok(state.text.endsWith('�ok'));
});
