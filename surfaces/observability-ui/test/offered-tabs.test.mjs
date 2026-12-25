// The Patches and Memories tabs are offered only when they have something to say.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// A DOM stub that knows where the focus is. As in a browser, an element that leaves the
// page or gets hidden loses it (`focused()` then says null).
let active = null;
class Node {
  constructor(tag) {
    Object.assign(this, { localName: tag, children: [], parentNode: null, attrs: new Map(), listeners: new Map(),
      _text: '', hidden: false, value: '', open: false, className: '', style: {}, dataset: {} });
    this.classList = { toggle() {}, contains: name => this.className.split(' ').includes(name) };
  }
  setAttribute(k, v) {
    this.attrs.set(k, String(v));
    if (k.startsWith('data-')) this.dataset[k.slice(5)] = String(v);
    if (k === 'class') this.className = String(v);
  }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  removeAttribute(k) { this.attrs.delete(k); }
  set textContent(t) { this.replaceChildren(); this._text = String(t); }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) {
    for (const it of items) {
      const node = typeof it === 'string' ? Object.assign(new Node('#text'), { _text: it }) : it;
      node.remove();
      node.parentNode = this;
      this.children.push(node);
    }
  }
  replaceChildren(...items) { for (const c of [...this.children]) c.remove(); this._text = ''; this.append(...items); }
  replaceWith(node) { const at = this.parentNode; at.children[at.children.indexOf(this)] = node; node.parentNode = at; this.parentNode = null; }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter(c => c !== this);
    this.parentNode = null;
  }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) || []), fn]); }
  dispatch(type, event = {}) { for (const fn of this.listeners.get(type) || []) fn({ type, preventDefault() {}, ...event }); }
  click() { this.dispatch('click'); }
  focus() { if (shows(this)) active = this; }
  getRootNode() { return { get activeElement() { return active; } }; }
  *walk() { yield this; for (const c of this.children) yield* c.walk(); }
  querySelectorAll(sel) {
    const matches = n => sel.startsWith('.') ? n.className.split(' ').includes(sel.slice(1))
      : sel === 'details[data-key]' ? n.localName === 'details' && 'key' in n.dataset
        : sel === '[data-focus]' ? n.attrs.has('data-focus') : n.localName === sel;
    return [...this.walk()].filter(n => n !== this && matches(n));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}
let page = null;
function shows(node) {
  while (node && node !== page && !node.hidden) node = node.parentNode;
  return node === page;
}
const focused = () => (active && shows(active) ? active : null);

globalThis.document = {
  createElement: tag => new Node(tag),
  createElementNS: (ns, tag) => new Node(tag),
  createTextNode: t => Object.assign(new Node('#text'), { _text: t }),
};
const { createPanel } = await import('../panel.mjs');

const PATCH = { id: 'p1', ts: '', summary: '', author: '', status: '', diff: 'd' };
const makeNode = (i, telemetry = {}) => ({
  id: `n${i}`, address: `root.c${i}`, label: `C ${i}`, description: '', kind: 'coglet', status: 'ok', sessions: [],
  parentId: null, ioContract: null, telemetry: { metrics: [], events: [], logs: [], ...telemetry },
});
const query = async () => [];

function setup(nodes, options = {}) {
  active = null;
  page = new Node('div');
  const panel = createPanel(page, { onClearSelection() {}, onZoomToNode() {} }, options);
  const model = { scope: 's', nodes: new Map(nodes.map(n => [n.id, n])), edges: [] };
  const tabs = page.querySelectorAll('button').filter(b => b.getAttribute('role') === 'tab');
  const h = {
    options, tabs,
    bar: page.querySelector('.inspector-tabs'),
    title: page.querySelector('h2'),
    body: page.querySelector('.sp-body'),
    tab: name => tabs.find(t => t.dataset.tab === name),
    offered: () => (h.bar.hidden ? [] : tabs.filter(t => !t.hidden).map(t => t.dataset.tab)),
    chosen: () => tabs.filter(t => t.getAttribute('aria-selected') === 'true').map(t => t.dataset.tab),
    select: (...ids) => panel.render(model, new Set(ids.length ? ids : ['n1'])),
    press: (from, key) => h.tab(from).dispatch('keydown', { key }),
  };
  return h;
}

test('a selection with nothing for them offers no tabs and hides the bar', () => {
  const h = setup([makeNode(1)]);
  h.select();
  assert.equal(h.bar.hidden, true);
  assert.deepEqual(h.chosen(), ['overview']);
  assert.ok(h.body.querySelector('.io-contract'));
});

test('Patches is offered for a patch history, an empty one included', () => {
  for (const patches of [[], [PATCH]]) {
    const h = setup([makeNode(1, { patches })]);
    h.select();
    assert.deepEqual(h.offered(), ['overview', 'patches']);
  }
});

test('Memories is offered for a memory list, or for one node the host can query', () => {
  const cases = [
    [[{ memories: [] }], {}, ['overview', 'memories']],
    [[{ memories: [{ id: 'm' }] }], {}, ['overview', 'memories']],
    [[{}], { onQueryMemories: query }, ['overview', 'memories']],
    [[{}], { onQueryMemories: 'no function' }, []],
    [[{}, {}], { onQueryMemories: query }, []],
    [[{ memories: [] }, {}], { onQueryMemories: query }, []],
    [[{ memories: [] }, { memories: [] }], {}, ['overview', 'memories']],
  ];
  for (const [telemetry, options, offered] of cases) {
    const h = setup(telemetry.map((t, i) => makeNode(i + 1, t)), options);
    h.select(...telemetry.map((_, i) => `n${i + 1}`));
    assert.deepEqual(h.offered(), offered, JSON.stringify([telemetry, Object.keys(options)]));
  }
});

test('arrow keys, Home and End move among the offered tabs only', () => {
  for (const [telemetry, other] of [[{ patches: [] }, 'patches'], [{ memories: [] }, 'memories']]) {
    const h = setup([makeNode(1, telemetry)]);
    h.select();
    const moves = [['overview', 'ArrowRight', other], [other, 'ArrowRight', 'overview'], ['overview', 'ArrowLeft', other],
      [other, 'ArrowLeft', 'overview'], ['overview', 'End', other], [other, 'Home', 'overview']];
    for (const [from, key, to] of moves) {
      h.press(from, key);
      assert.deepEqual(h.chosen(), [to], `${other}: ${from} ${key}`);
      assert.equal(focused(), h.tab(to), `${other}: ${from} ${key}`);
    }
  }
});

test('an update that takes the chosen tab away goes to Overview; focus goes to its tab, or to the title', () => {
  for (const [left, target] of [[{ memories: [] }, h => h.tab('overview')], [{}, h => h.title]]) {
    for (const from of [h => h.tab('patches'), h => h.body.querySelector('summary')]) {
      const node = makeNode(1, { patches: [PATCH], ...left });
      const h = setup([node]);
      h.select();
      h.tab('patches').click();
      from(h).focus();
      assert.ok(focused());
      delete node.telemetry.patches;
      h.select();
      assert.deepEqual(h.chosen(), ['overview']);
      assert.equal(h.body.querySelector('.patches-panel'), null);
      assert.ok(h.body.querySelector('.io-contract'));
      assert.equal(focused(), target(h));
    }
  }
  assert.equal(setup([makeNode(1)]).title.getAttribute('tabindex'), '-1');
});

test('a host that takes its memory query back takes the tab and its form away', () => {
  const h = setup([makeNode(1)], { onQueryMemories: query });
  h.select();
  h.tab('memories').click();
  h.body.querySelector('input').focus();
  delete h.options.onQueryMemories;
  h.select();
  assert.deepEqual(h.chosen(), ['overview']);
  assert.equal(h.bar.hidden, true);
  assert.equal(focused(), h.title);
});

test('focus on the Overview tab does not go with the hidden tab bar', () => {
  const node = makeNode(1, { patches: [] });
  const h = setup([node]);
  h.select();
  h.tab('overview').focus();
  delete node.telemetry.patches;
  h.select();
  assert.equal(focused(), h.title);
});

test('focus on a control that stays is kept when the chosen tab goes', () => {
  const node = makeNode(1, { patches: [] });
  const h = setup([node]);
  h.select();
  h.tab('patches').click();
  const zoom = () => page.querySelectorAll('[data-focus]').find(n => n.getAttribute('data-focus') === 'zoom');
  zoom().focus();
  delete node.telemetry.patches;
  h.select();
  assert.equal(focused(), zoom());
});

test('focus outside the panel stays where it is when the chosen tab goes', () => {
  const node = makeNode(1, { patches: [] });
  const h = setup([node]);
  h.select();
  h.tab('patches').click();
  const outside = new Node('button');
  page.append(outside);
  outside.focus();
  delete node.telemetry.patches;
  h.select();
  assert.equal(focused(), outside);
});

test('a tab that comes with an update is offered without moving the reader', () => {
  const node = makeNode(1);
  const h = setup([node]);
  h.select();
  node.telemetry.patches = [];
  h.select();
  assert.deepEqual(h.offered(), ['overview', 'patches']);
  assert.deepEqual(h.chosen(), ['overview']);
});

test('the stylesheet hides the hidden tab bar, which is otherwise a flex box', () => {
  const css = readFileSync(new URL('../styles.css', import.meta.url), 'utf8');
  assert.match(css, /\.obs-root \.inspector-tabs\[hidden\]\s*\{\s*display:\s*none/);
});
