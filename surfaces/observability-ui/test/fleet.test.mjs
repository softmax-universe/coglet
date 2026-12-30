// What a fleet host adds to the table: filter words, facets, saved filters, marks and partial sums.
import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { rowsOf, shownRows, textOf, Rates } from '../rows.mjs';
import { chosenIn, cogletsAt, countMatches, facetCounts, markOf, savedFrom, toggleMarks, toggleToken, tokenTest, viewState } from '../fleet.mjs';

const coglet = (id, more = {}, stats = {}) => ({
  id, label: id, kind: 'coglet', cogletType: 'coglet', status: 'running', role: 'worker',
  stats: { at: 1000, owner: 'user:demo', waiting: 0, failed: 0, ...stats }, fields: { runtime: 'local', adapter: [] }, ...more,
});
const model = normalizeSnapshot({ scope: 's', root: { id: 'root', label: 'root', kind: 'group', cogletType: 'directory', status: 'idle', children: [
  { id: 'dir', label: 'dir', kind: 'group', cogletType: 'directory', status: 'idle', children: [
    coglet('a', { status: 'paused', fields: { runtime: 'laptop', adapter: ['mail', 'web'] } }, { waiting: 3 }),
    coglet('b', {}, { waiting: null }),
  ] },
  coglet('c', { role: 'Lane Desk', status: 'faulted' }),
] } });
const rows = rowsOf(model, new Rates());
const view = query => ({ sort: 'name', down: false, tree: false, query, group: '', activeOnly: false, collapsed: new Set(), language: true });
const found = query => shownRows(rows, view(query)).filter(r => r.coglet).map(r => r.id).sort();

test('filter words name values or compare numbers, and a number that is not known matches nothing', () => {
  assert.deepEqual(found('state:paused'), ['a']);
  assert.deepEqual(found('state:paused,faulted'), ['a', 'c']);
  assert.deepEqual(found('runtime:laptop adapter:web'), ['a']);
  assert.deepEqual(found('role:lane_desk'), ['c']);
  assert.deepEqual(found('wait>0'), ['a']);
  assert.deepEqual(found('wait<1'), ['c'], 'b did not report how many wait');
  assert.deepEqual(found('is:attention'), ['c']);
  assert.deepEqual(found('state:'), ['a', 'b', 'c'], 'a word under way hides nothing');
  assert.equal(tokenTest('dir/a'), null, 'anything else is text');
  assert.equal(countMatches(rows, 'dir state:paused', textOf), 1);
  assert.deepEqual(shownRows(rows, { ...view('state:paused'), language: false }), [], 'without a fleet host it is text');
});

test('a facet counts the values of coglets and switches them in the filter', () => {
  assert.deepEqual(facetCounts(rows, 'runtime'), [['local', 2], ['laptop', 1]]);
  assert.deepEqual(facetCounts(rows, 'adapter'), [['mail', 1], ['web', 1]]);
  let query = toggleToken('dir', 'state', 'paused');
  assert.equal(query, 'dir state:paused');
  query = toggleToken(query, 'state', 'faulted');
  assert.deepEqual(chosenIn(query, 'state'), ['paused', 'faulted']);
  assert.equal(toggleToken(toggleToken(query, 'state', 'paused'), 'state', 'faulted'), 'dir');
});

test('a mark on a folder is a mark on every coglet below it', () => {
  const marks = new Set();
  assert.deepEqual(cogletsAt(rows, 'dir'), ['a', 'b']);
  toggleMarks(marks, ['a']);
  assert.equal(markOf(marks, cogletsAt(rows, 'dir')), 'some');
  toggleMarks(marks, cogletsAt(rows, 'dir'));
  assert.equal(markOf(marks, cogletsAt(rows, 'dir')), 'all');
  assert.deepEqual(cogletsAt(rows, 'c'), ['c'], "a coglet's row stands for that coglet alone");
  toggleMarks(marks, cogletsAt(rows, 'dir'));
  assert.equal(marks.size, 0);
});

test('a folder knows which of its sums lack a part', () => {
  assert.equal(rows.get('dir').sum.waiting, 3);
  assert.ok(rows.get('dir').partial.has('waiting'));
  assert.ok(rows.get('root').partial.has('waiting'));
  assert.ok(!rows.get('dir').partial.has('failed'));
});

test('views share one state, and saved filters of the browser are read with care', () => {
  const shared = { query: 'wait>0' };
  const state = viewState(shared, { query: '', saved: ['fail>0'] });
  assert.equal(state, shared);
  assert.equal(state.query, 'wait>0');
  assert.deepEqual(state.saved, ['fail>0']);
  assert.ok(state.marks instanceof Set);
  assert.deepEqual(savedFrom('["a","a",1," "]'), ['a']);
  assert.deepEqual(savedFrom('{'), []);
});


test('an entirely unknown intermediate folder preserves missing contributions for ancestors', () => {
  const nested = normalizeSnapshot({ scope: 's', root: { id: 'root', label: 'root', kind: 'group', children: [
    { id: 'unknown', label: 'unknown', kind: 'group', children: [coglet('missing', {}, { waiting: null })] },
    coglet('known', {}, { waiting: 3 }),
  ] } });
  const r = rowsOf(nested, new Rates());
  assert.equal(r.get('unknown').sum.waiting, null);
  assert.ok(r.get('unknown').partial.has('waiting'));
  assert.equal(r.get('root').sum.waiting, 3);
  assert.ok(r.get('root').partial.has('waiting'));
});

test('a counted parent marks its own missing number in its subtotal', () => {
  const nested = normalizeSnapshot({ scope: 's', root: { id: 'root', label: 'root', kind: 'group', children: [
    coglet('parent', { children: [coglet('child', {}, { waiting: 3 })] }, { waiting: null }),
  ] } });
  const r = rowsOf(nested, new Rates());
  assert.equal(r.get('parent').sum.waiting, 3);
  assert.ok(r.get('parent').partial.has('waiting'));
  assert.ok(r.get('root').partial.has('waiting'));
  assert.ok(!r.get('child').partial.has('waiting'));
});
