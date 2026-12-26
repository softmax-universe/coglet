import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';

// Just enough DOM for panel.mjs. It has no innerHTML: text reaches it only through textContent.
class StubNode {
  constructor(tag) {
    Object.assign(this, { localName: tag, children: [], parentNode: null, attrs: new Map(), dataset: {}, style: {},
      className: '', hidden: false, disabled: false, value: '', open: false, _text: '' });
    this.classList = {
      toggle: (name, force) => {
        const set = new Set(this.className.split(/\s+/).filter(Boolean));
        if (force ?? !set.has(name)) set.add(name); else set.delete(name);
        this.className = [...set].join(' ');
      },
    };
  }
  setAttribute(k, v) {
    this.attrs.set(k, String(v));
    if (k === 'class') this.className = String(v);
    if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-(\w)/g, (_, c) => c.toUpperCase())] = String(v);
  }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  set textContent(t) { this.children = []; this._text = String(t); }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) {
    for (const it of items) {
      const node = typeof it === 'string' ? Object.assign(new StubNode('#text'), { _text: it }) : it;
      node.parentNode = this;
      this.children.push(node);
    }
  }
  replaceChildren(...items) { this.children = []; this._text = ''; this.append(...items); }
  remove() {}
  addEventListener() {}
  *walk() { yield this; for (const c of this.children) yield* c.walk(); }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
  querySelectorAll(sel) {
    return [...this.walk()].filter(n => n !== this
      && (sel.startsWith('.') ? n.className.split(/\s+/).includes(sel.slice(1)) : n.localName === sel));
  }
}
globalThis.document = { createElement: tag => new StubNode(tag), createElementNS: (ns, tag) => new StubNode(tag),
  createTextNode: t => Object.assign(new StubNode('#text'), { _text: String(t) }) };

const { createPanel } = await import('../panel.mjs');

const modelOf = edges => normalizeSnapshot({ scope: 's', edges,
  root: { id: 'r', label: 'r', children: ['a', 'b', 'c', 'd'].map(id => ({ id, label: id })) } });

function shown(edges, ...selected) {
  const build = typeof selected[0] === 'function' ? selected.shift() : modelOf;
  const root = new StubNode('div');
  root.id = 'root';
  const panel = createPanel(root, { onClearSelection() {}, onZoomToNode() {} });
  const render = next => panel.render(build(next), new Set(selected));
  render(edges);
  // Each row: the address, then its lines.
  const rows = () => root.querySelectorAll('.peer-row').map(row =>
    [row.children[0].textContent, ...row.querySelector('.peer-wires').children.map(c => c.textContent)]);
  return { root, render, rows };
}
const address = id => modelOf([]).nodes.get(id).address;
const wire = (source, target, stream = 'data', label) => ({ id: `${source}-${target}-${stream}-${label}`, source, target, stream, label });

test('a peer row says which way each wire goes, its stream and its label', () => {
  const h = shown([
    wire('a', 'b', 'data', 'voice.utterance'),
    wire('c', 'a', 'policy'),
    wire('b', 'c', 'data', 'not.of.this.selection'),
  ], 'a');
  assert.deepEqual(h.rows(), [
    [address('b'), 'To peer · data · voice.utterance'],
    [address('c'), 'From peer · policy'],
  ]);
});

test('several wires to one peer stand in one row, and a stream that goes both ways says so once', () => {
  const h = shown([
    wire('a', 'b', 'data', 'task'),
    wire('b', 'a', 'data', 'task'),
    wire('b', 'a', 'exceptions', 'trap'),
    wire('a', 'b', 'policy'),
  ], 'a');
  assert.ok(h.root.textContent.includes('Connected Peers (1)'));
  assert.deepEqual(h.rows(), [
    [address('b'), 'To and from peer · data · task', 'From peer · exceptions · trap', 'To peer · policy'],
  ]);
});

test('with several nodes selected the way is that of the selection, and wires between them are not peers', () => {
  const h = shown([
    wire('a', 'b', 'data', 'inside'),
    wire('a', 'c', 'data'),
    wire('c', 'b', 'data'),
    wire('d', 'a', 'patches'),
    wire('d', 'b', 'patches'),
  ], 'a', 'b');
  assert.deepEqual(h.rows(), [
    [address('c'), 'To and from peer · data'],
    [address('d'), 'From peer · patches'],
  ]);
});

test('an update that changes only the way, the stream or the label of a wire draws the panel again', () => {
  const h = shown([wire('a', 'b', 'data', 'one')], 'a');
  const line = () => h.rows()[0][1];
  for (const [next, expected] of [
    [wire('b', 'a', 'data', 'one'), 'From peer · data · one'],
    [wire('b', 'a', 'policy', 'one'), 'From peer · policy · one'],
    [wire('b', 'a', 'policy', 'two'), 'From peer · policy · two'],
    [wire('b', 'a', 'policy'), 'From peer · policy'],
  ]) {
    h.render([next]);
    assert.equal(line(), expected);
  }
  const row = h.root.querySelector('.peer-row');
  h.render([wire('b', 'a', 'policy')]);
  assert.equal(h.root.querySelector('.peer-row'), row, 'nothing changed, so nothing is drawn again');
});

// g holds a, h and, inside h, c. b and d stand beside g.
const grouped = edges => normalizeSnapshot({ scope: 's', edges, root: { id: 'r', label: 'r', children: [
  { id: 'g', label: 'g', children: [{ id: 'a', label: 'a' }, { id: 'h', label: 'h', children: [{ id: 'c', label: 'c' }] }] },
  { id: 'b', label: 'b' }, { id: 'd', label: 'd' },
] } });
const at = id => grouped([]).nodes.get(id).address;

test('a selected group lists the peers outside it, each way, and no wire inside it', () => {
  const h = shown([
    wire('a', 'b', 'data', 'out'),
    wire('d', 'c', 'policy', 'in'), // two levels down
    wire('c', 'b', 'data', 'out'), // the same line from another node inside
    wire('a', 'c', 'data', 'inside'),
    wire('g', 'a', 'data', 'inside'),
    wire('b', 'd', 'data', 'outside'),
  ], grouped, 'g');
  assert.ok(h.root.textContent.includes('Connected Peers (2)'));
  assert.deepEqual(h.rows(), [
    [at('b'), 'To peer · data · out'],
    [at('d'), 'From peer · policy · in'],
  ]);
});

test('a node selected with a group is a peer of neither', () => {
  const h = shown([wire('a', 'b'), wire('c', 'd')], grouped, 'g', 'b');
  assert.deepEqual(h.rows(), [[at('d'), 'To peer · data']]);
});

test('an update that changes a wire of a child of the selected group draws the panel again', () => {
  const h = shown([wire('a', 'b', 'data', 'one')], grouped, 'g');
  for (const [next, expected] of [
    [wire('b', 'a', 'data', 'one'), [at('b'), 'From peer · data · one']],
    [wire('c', 'b', 'data', 'two'), [at('b'), 'To peer · data · two']],
    [wire('c', 'd', 'data', 'two'), [at('d'), 'To peer · data · two']],
  ]) {
    h.render([next]);
    assert.deepEqual(h.rows(), [expected]);
  }
  h.render([wire('c', 'a')]);
  assert.deepEqual(h.rows(), []);
});

// Of the section for the wires between the selected nodes: its heading, then each row's lines, or what it says.
const between = h => {
  const sec = h.root.querySelector('.selected-wires');
  if (!sec) return null;
  const rows = sec.querySelectorAll('.wire-row');
  return [sec.querySelector('h3').textContent,
    ...(rows.length ? rows.map(r => r.children.map(c => c.textContent)) : [sec.querySelector('.obs-empty').textContent])];
};
const NONE = ['Wires Between Selected (0)', 'No wire between the selected nodes.'];

test('several selected nodes list each wire between them, from and to, and none that leaves them', () => {
  const h = shown([
    wire('a', 'b', 'data', 'task'),
    wire('b', 'a', 'exceptions'),
    wire('a', 'c', 'data', 'leaves'),
    wire('c', 'd', 'data', 'outside'),
  ], 'a', 'b');
  assert.deepEqual(between(h), ['Wires Between Selected (2)',
    [`${address('a')} → ${address('b')}`, 'data · task'],
    [`${address('b')} → ${address('a')}`, 'exceptions'],
  ]);
  assert.deepEqual(h.rows(), [[address('c'), 'To peer · data · leaves']]);
});

test('several selected nodes without a wire between them say that there is none', () => {
  assert.deepEqual(between(shown([wire('a', 'c'), wire('d', 'b')], 'a', 'b')), NONE);
});

test('one selected node has no section for wires between nodes', () => {
  assert.equal(between(shown([wire('a', 'b')], 'a')), null);
});

test('an update that adds, changes or removes a wire between the selected nodes changes the list', () => {
  const h = shown([], 'a', 'b');
  assert.deepEqual(between(h), NONE);
  for (const [next, ends, kind] of [
    [wire('a', 'b', 'data', 'one'), ['a', 'b'], 'data · one'],
    [wire('b', 'a', 'data', 'one'), ['b', 'a'], 'data · one'],
    [wire('b', 'a', 'policy', 'two'), ['b', 'a'], 'policy · two'],
  ]) {
    h.render([next]);
    assert.deepEqual(between(h), ['Wires Between Selected (1)', [ends.map(address).join(' → '), kind]]);
  }
  const row = h.root.querySelector('.wire-row');
  h.render([wire('b', 'a', 'policy', 'two')]);
  assert.equal(h.root.querySelector('.wire-row'), row, 'nothing changed, so nothing is drawn again');
  h.render([]);
  assert.deepEqual(between(h), NONE);
});

test('an end inside a selected group counts for it, and a wire inside one selected node is not between two', () => {
  const edges = [wire('c', 'b', 'data', 'from.inside'), wire('a', 'c', 'data', 'within'), wire('b', 'd')];
  assert.deepEqual(between(shown(edges, grouped, 'g', 'b')),
    ['Wires Between Selected (1)', [`${at('c')} → ${at('b')}`, 'data · from.inside']]);
  // With the child selected too, it is an end of its own.
  assert.deepEqual(between(shown(edges, grouped, 'g', 'a')),
    ['Wires Between Selected (1)', [`${at('a')} → ${at('c')}`, 'data · within']]);
});

test('a label of a wire between selected nodes is shown as text', () => {
  const label = '<img src=x onerror=alert(1)>';
  const h = shown([wire('a', 'b', 'data', label)], 'a', 'b');
  assert.equal(between(h)[1][1], `data · ${label}`);
  assert.equal(h.root.querySelector('img'), null);
});

// Of each entry in the list of selected nodes: its lines.
const picked = h => h.root.querySelectorAll('.multi-what').map(e => e.children.map(c => c.textContent));
const withNodes = children => () => normalizeSnapshot({ scope: 's', edges: [], root: { id: 'r', label: 'r', children } });
const built = children => withNodes(children)().nodes;

test('several selected nodes each show their state and reason, and no text for one without any', () => {
  const evil = '<img src=x onerror=alert(1)>';
  const children = [
    { id: 'a', label: 'a', status: 'faulted', note: 'disk quota exceeded', subtitle: 'stopped' },
    { id: 'b', label: 'b', status: 'paused', subtitle: evil },
    { id: 'c', label: 'c', status: 'healthy' },
    { id: 'd', label: 'd', note: '', subtitle: '' },
  ];
  const h = shown([], withNodes(children), 'a', 'b', 'c', 'd');
  const at = id => built(children).get(id).address;
  assert.deepEqual(picked(h), [
    [at('a'), 'Status: faulted', 'disk quota exceeded'],
    [at('b'), 'Status: paused', evil],
    [at('c'), 'Status: healthy'],
    [at('d'), 'Status: unknown'],
  ]);
  assert.equal(h.root.querySelector('img'), null);
});

test('an update that changes the state, note or subtitle of a selected node changes its entry', () => {
  const a = { id: 'a', label: 'a', status: 'healthy' };
  const children = [a, { id: 'b', label: 'b', status: 'healthy' }];
  const h = shown([], withNodes(children), 'a', 'b');
  for (const [change, expected] of [
    [{ status: 'error' }, ['Status: error']],
    [{ note: 'exit 1' }, ['Status: error', 'exit 1']],
    [{ note: 'exit 2' }, ['Status: error', 'exit 2']],
    [{ note: null, subtitle: 'restarting' }, ['Status: error', 'restarting']],
    [{ subtitle: '' }, ['Status: error']],
  ]) {
    Object.assign(a, change);
    h.render([]);
    assert.deepEqual(picked(h)[0].slice(1), expected);
  }
});

test('a label is shown as text, whatever it looks like', () => {
  const label = '<img src=x onerror=alert(1)>';
  const h = shown([wire('a', 'b', 'data', label)], 'a');
  assert.deepEqual(h.rows(), [[address('b'), `To peer · data · ${label}`]]);
  assert.equal(h.root.querySelector('img'), null);
});
