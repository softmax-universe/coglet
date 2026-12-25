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
  const root = new StubNode('div');
  root.id = 'root';
  const panel = createPanel(root, { onClearSelection() {}, onZoomToNode() {} });
  const render = next => panel.render(modelOf(next), new Set(selected));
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

test('a label is shown as text, whatever it looks like', () => {
  const label = '<img src=x onerror=alert(1)>';
  const h = shown([wire('a', 'b', 'data', label)], 'a');
  assert.deepEqual(h.rows(), [[address('b'), `To peer · data · ${label}`]]);
  assert.equal(h.root.querySelector('img'), null);
});
