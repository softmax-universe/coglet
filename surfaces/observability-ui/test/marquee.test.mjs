import test from 'node:test';
import assert from 'node:assert/strict';
import { normalizeSnapshot, marqueeHits } from '../model.mjs';

const node = (id, children = [], kind = 'group') => ({ id, label: id, kind, children });
const coglet = (id, children) => node(id, children, 'coglet');
const build = (child) => normalizeSnapshot({ scope: 't', root: coglet('root', [child]) });
const over = (model, ...ids) => {
  const nodes = ids.map(id => model.nodes.get(id));
  return {
    x0: Math.min(...nodes.map(n => n.x)), y0: Math.min(...nodes.map(n => n.y)),
    x1: Math.max(...nodes.map(n => n.x + n.w)), y1: Math.max(...nodes.map(n => n.y + n.h)),
  };
};

test('marquee takes the deep cards it covers, not the folder around them', () => {
  const model = build(node('cloud', [node('a', [node('b', [coglet('x'), coglet('y')])])]));
  assert.equal(model.nodes.get('x').depth, 4);
  assert.deepEqual(marqueeHits(model, over(model, 'x', 'y'), 1, 0), new Set(['x', 'y']));
});

test('marquee takes a compact card at low zoom and its parts once they are drawn', () => {
  const model = build(node('cloud', [node('a', [coglet('box', [coglet('x'), coglet('y')])])]));
  assert.equal(model.nodes.get('box')._lod2Container, true);
  const rect = over(model, 'x', 'y');
  assert.deepEqual(marqueeHits(model, rect, 1, 0), new Set(['box']));
  assert.deepEqual(marqueeHits(model, rect, 1, 1), new Set(['x', 'y']));
});
