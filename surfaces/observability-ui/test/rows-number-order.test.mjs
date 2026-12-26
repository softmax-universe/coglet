import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { Rates, rowsOf, shownRows } from '../rows.mjs';

const coglet = (id, more = {}) => ({ id, label: id, kind: 'coglet', status: 'idle', ...more });
const rowsFor = (...children) => rowsOf(normalizeSnapshot({ scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'idle', children } }), new Rates());
/** The shown coglets, without the root that the tree also has. */
const ids = (rows, sort, tree, down) => shownRows(rows, { sort, down, tree, query: '', group: '', activeOnly: false, collapsed: new Set() })
  .map(r => r.id).filter(id => id !== 'root');

for (const tree of [true, false]) {
  const shape = tree ? 'tree' : 'list';

  test(`the ${shape} sorts names with numbers in number order, both ways`, () => {
    const rows = rowsFor(coglet('worker-10'), coglet('worker-2'), coglet('worker-1'));
    assert.deepEqual(ids(rows, 'name', tree, false), ['worker-1', 'worker-2', 'worker-10']);
    assert.deepEqual(ids(rows, 'name', tree, true), ['worker-10', 'worker-2', 'worker-1']);
  });

  test(`in the ${shape}, rows that tie on another column are in number order of their names`, () => {
    const rows = rowsFor(coglet('worker-10'), coglet('worker-2'));
    for (const sort of ['word', 'type', 'busy']) {
      for (const down of [false, true]) assert.deepEqual(ids(rows, sort, tree, down), ['worker-2', 'worker-10'], `${sort}, down: ${down}`);
    }
  });
}

test('names that differ only in leading zeros keep one order, however they arrive', () => {
  for (const children of [['worker-1', 'worker-01'], ['worker-01', 'worker-1']]) {
    assert.deepEqual(ids(rowsFor(...children.map(id => coglet(id))), 'word', false, false), ['worker-01', 'worker-1']);
  }
});
