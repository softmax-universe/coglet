import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
const source = await readFile(new URL('../web/js/activity-log.js', import.meta.url), 'utf8');
const { logLimit, logSnapshot, logSummary } = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
test('unsigned limits default and clamp without rounding overflow', () => {
  assert.equal(logLimit(), 100);
  for (const [value, expected] of [['0', 1], ['0001', 1], ['100', 100], ['500', 500], ['501', 500], ['18446744073709551615', 500]]) assert.equal(logLimit(value), expected);
  for (const value of ['', ' 1', '+1', '-1', '1.0', '1e2', '18446744073709551616']) assert.throws(() => logLimit(value));
});
test('snapshots preserve unknowns and absence; refuse malformed or unbounded entries', () => {
  const value = { entries: [{ id: 'fallback-0', kind: 'talk', future: { a: true } }], future: true };
  assert.equal(logSnapshot(value, 100), value);
  assert.equal(Object.hasOwn(value.entries[0], 'ts_ms'), false);
  assert.equal(logSummary(value.entries[0]), undefined);
  for (const value of [null, [], { entries: null }, { entries: [null] }, { entries: [{ kind: 'log' }] }, { entries: [{ id: 'x' }] }, { entries: Array(501).fill({ id: 'x', kind: 'log' }) }, { entries: [], extra: 'x'.repeat(2097152) }]) assert.throws(() => logSnapshot(value, 500));
});
test('summary uses only supplied text, prioritizes summary and bounds fallback', () => {
  for (const key of ['title', 'text', 'content', 'message', 'body']) assert.equal(logSummary({ [key]: 'x'.repeat(300) }), 'x'.repeat(280));
  assert.equal(logSummary({ body: '🐝'.repeat(300) }), '🐝'.repeat(280));
  assert.equal(logSummary({ title: 'title', body: 'body', summary: 'actual' }), 'actual');
  assert.equal(logSummary({ summary: '', title: 'title' }), '');
  assert.equal(logSummary({ content: { text: 'not a string' }, ts_ms: 123 }), undefined);
});
