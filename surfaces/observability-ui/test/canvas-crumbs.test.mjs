import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// The breadcrumbs keep the keyboard focus over a redraw. The stub does what a browser does here:
// an element taken out of the page is no longer the active one.

let active = null;

class FakeNode {
  constructor(tag) {
    Object.assign(this, { tagName: tag, attrs: new Map(), children: [], parentNode: null, listeners: new Map(), style: {}, dataset: {}, textContent: '' });
    const set = new Set();
    this.classList = {
      add: (...c) => c.forEach(x => set.add(x)), remove: (...c) => c.forEach(x => set.delete(x)),
      contains: c => set.has(c), toggle: (c, on) => (on ? set.add(c) : set.delete(c)),
    };
  }
  set className(v) { String(v).split(/\s+/).filter(Boolean).forEach(c => this.classList.add(c)); }
  setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'class') this.className = v; }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  append(...kids) { for (const k of kids) if (typeof k !== 'string') { k.parentNode = this; this.children.push(k); } }
  replaceChildren(...kids) {
    for (const c of this.children) { if (c.contains(active)) active = null; c.parentNode = null; }
    this.children = [];
    this.append(...kids);
  }
  remove() {}
  get firstChild() { return this.children[0] || null; }
  get childElementCount() { return this.children.length; }
  contains(node) { for (let n = node; n; n = n.parentNode) if (n === this) return true; return false; }
  closest(sel) { for (let n = this; n; n = n.parentNode) if (n.classList.contains(sel.slice(1))) return n; return null; }
  getRootNode() { return { activeElement: active }; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 1200, height: 800 }; }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) || []), fn]); }
  removeEventListener() {}
  /** A button pressed by Enter or Space gets this. */
  click() { for (const fn of this.listeners.get('click') || []) fn({ target: this, stopPropagation() {} }); }
  matches() { return false; }
  focus() { active = this; }
}

Object.assign(globalThis, {
  document: { createElement: tag => new FakeNode(tag), createElementNS: (_, tag) => new FakeNode(tag) },
  window: { addEventListener() {}, removeEventListener() {} },
  requestAnimationFrame: () => 1,
  cancelAnimationFrame() {},
});
const { createCanvas } = await import('../canvas.mjs');

const find = (node, pred) => (pred(node) ? node : node.children.reduce((hit, c) => hit || find(c, pred), null));

function setup() {
  active = null;
  const rootEl = new FakeNode('div');
  const canvas = createCanvas(rootEl, 'b', { onZoomChange() {}, onSelectionChange() {} });
  const nav = find(rootEl, n => n.classList.contains('obs-breadcrumbs'));
  const map = find(rootEl, n => n.classList.contains('obs-viewport'));
  const model = normalizeSnapshot(createDemoSnapshot());
  canvas.setModel(model, true);
  canvas.selectSingle('alpha.ctrl');
  const buttons = () => nav.children.filter(c => c.tagName === 'button');
  const card = id => find(map, n => n.dataset.nodeId === id);
  return { canvas, model, buttons, card };
}

/** The demo picture with one card drawn differently. */
function changed(model, id) {
  const next = normalizeSnapshot(createDemoSnapshot());
  next.nodes.get(id).status = model.nodes.get(id).status === 'error' ? 'healthy' : 'error';
  return next;
}

test('a redraw with the same trail keeps the breadcrumb buttons and their focus', () => {
  const { canvas, model, buttons, card } = setup();
  const before = buttons(), oldCard = card('beta');
  assert.equal(before.length, 3);
  before[1].focus();
  canvas.setModel(changed(model, 'beta'), false);
  assert.notEqual(card('beta'), oldCard, 'drawn again');
  assert.equal(buttons().length, before.length);
  buttons().forEach((b, i) => assert.equal(b, before[i]));
  assert.equal(active, before[1]);
  canvas.resetLayout();
  assert.equal(active, before[1]);
});

test('pressing an ancestor breadcrumb leaves the focus on the button of that card', () => {
  const { buttons } = setup();
  const ancestor = buttons()[1], name = ancestor.textContent;
  ancestor.focus();
  ancestor.click();
  assert.equal(buttons().length, 2);
  assert.notEqual(buttons()[1], ancestor, 'the trail was rebuilt');
  assert.equal(buttons()[1].textContent, name);
  assert.equal(active, buttons()[1]);
});

test('a new trail without the focused card gives the focus to its last button', () => {
  const { canvas, buttons } = setup();
  buttons()[2].focus();
  canvas.selectOnly('beta');
  assert.equal(active, buttons().at(-1));
});

test('a new trail does not take the focus from elsewhere', () => {
  const { canvas, card } = setup();
  const elsewhere = card('beta');
  elsewhere.focus();
  canvas.selectOnly('beta');
  assert.equal(active, elsewhere);
});

test('a new scope and clear() still empty the breadcrumbs', () => {
  const { canvas, buttons } = setup();
  const old = buttons();
  old[0].focus();
  canvas.setModel(normalizeSnapshot(createDemoSnapshot()), true);
  assert.ok(buttons().length > 0);
  assert.ok(buttons().every(b => !old.includes(b)));
  assert.equal(active, null);
  canvas.clear();
  assert.equal(buttons().length, 0);
});
