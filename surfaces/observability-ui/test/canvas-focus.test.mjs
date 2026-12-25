import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// Keyboard focus brings a card into view. The stub does what a browser does for focus: `focus`
// and `blur` on the element, `activeElement`, and `:focus-visible` unless a press gave the focus.

let active = null;

class FakeNode {
  constructor(tag) {
    Object.assign(this, { tagName: tag, attrs: new Map(), children: [], parentNode: null, listeners: new Map(), style: {}, dataset: {}, byPress: false });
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
  replaceChildren(...kids) { for (const c of this.children) c.parentNode = null; this.children = []; this.append(...kids); }
  remove() {}
  get firstChild() { return this.children[0] || null; }
  get childElementCount() { return this.children.length; }
  contains(node) { for (let n = node; n; n = n.parentNode) if (n === this) return true; return false; }
  closest(sel) { for (let n = this; n; n = n.parentNode) if (n.classList.contains(sel.slice(1))) return n; return null; }
  getRootNode() { return { activeElement: active }; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 1200, height: 800 }; }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) || []), fn]); }
  removeEventListener() {}
  dispatch(type, init = {}) {
    const ev = { type, target: this, button: 0, preventDefault() {}, stopPropagation() {}, ...init };
    for (const fn of this.listeners.get(type) || []) fn(ev);
  }
  matches(sel) { assert.equal(sel, ':focus-visible'); return active === this && !this.byPress; }
  // As in a browser, no element is the active one while another loses the focus to the next.
  focus() { if (active === this) return; const old = active; active = null; old?.dispatch('blur'); active = this; this.dispatch('focus'); }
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
  const canvas = createCanvas(rootEl, 'f', { onZoomChange() {}, onSelectionChange() {} });
  const viewport = find(rootEl, n => n.classList.contains('obs-viewport'));
  const model = normalizeSnapshot(createDemoSnapshot());
  canvas.setModel(model, true);
  const card = id => find(viewport, n => n.dataset.nodeId === id);
  /** Zooms about the top left corner of the view. */
  const zoomTo = z => {
    while (Math.abs(canvas.getCamera().z - z) > 1e-9) {
      const deltaY = Math.log(z / canvas.getCamera().z) / -0.0022;
      viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: Math.max(-120, Math.min(120, deltaY)) });
    }
  };
  /** Drags the map so that the card's top left lands at this point of the view. */
  const place = (id, x, y) => {
    const c = canvas.getCamera(), n = model.nodes.get(id);
    const to = { clientX: 500 + x - n.x * c.z - c.x, clientY: 500 + y - n.y * c.z - c.y };
    const at = { pointerId: 1, buttons: 1, target: viewport };
    viewport.dispatch('pointerdown', { ...at, clientX: 500, clientY: 500 });
    viewport.dispatch('pointermove', { ...at, clientX: 600, clientY: 600 });
    viewport.dispatch('pointermove', { ...at, ...to });
    viewport.dispatch('pointerup', { ...at, ...to });
  };
  /** The card's box in the view. */
  const box = id => {
    const c = canvas.getCamera(), n = model.nodes.get(id);
    return { x: c.x + n.x * c.z, y: c.y + n.y * c.z, w: n.w * c.z, h: n.h * c.z };
  };
  return { canvas, viewport, model, card, zoomTo, place, box };
}

const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-6, `${a} !~ ${b}`);
const ID = 'alpha.ctrl';

test('keyboard focus pans an off-screen card just into view, at the same zoom', () => {
  const { canvas, card, zoomTo, place, box } = setup();
  zoomTo(1);
  const { w, h } = box(ID);
  assert.ok(w < 1100 && h < 700, 'the card fits in the view');
  for (const [from, to] of [
    [[-2000, 100], [12, 100]], // left
    [[3000, 100], [1200 - 12 - w, 100]], // right
    [[100, -900], [100, 48]], // above, clear of the breadcrumbs
    [[100, 2000], [100, 800 - 12 - h]], // below
    [[-2000, 2000], [12, 800 - 12 - h]],
  ]) {
    place(ID, ...from);
    active = null;
    card(ID).focus();
    near(box(ID).x, to[0]);
    near(box(ID).y, to[1]);
    assert.equal(canvas.getCamera().z, 1);
  }
});

test('keyboard focus leaves a fully visible card where it is, also at the edges of the view', () => {
  const { canvas, card, zoomTo, place, box } = setup();
  zoomTo(1);
  const { w, h } = box(ID);
  for (const at of [[100, 100], [0, 0], [1200 - w, 800 - h]]) {
    place(ID, ...at);
    const before = canvas.getCamera();
    active = null;
    card(ID).focus();
    assert.deepEqual(canvas.getCamera(), before);
  }
});

test('a card larger than the view shows its top left', () => {
  const { canvas, card, zoomTo, place, box } = setup();
  zoomTo(4);
  assert.ok(box(ID).w > 1200 && box(ID).h > 800);
  place(ID, -700, -500);
  card(ID).focus();
  near(box(ID).x, 12);
  near(box(ID).y, 48);
  assert.equal(canvas.getCamera().z, 4);
});

test('a card that only just fits the view is shown whole, with less margin', () => {
  const { card, zoomTo, place, box } = setup();
  zoomTo(1);
  zoomTo(780 / box(ID).h);
  for (const y of [-3000, 3000]) {
    place(ID, 0, y);
    active = null;
    card(ID).focus();
    assert.ok(box(ID).y >= -1e-6 && box(ID).y + box(ID).h <= 800 + 1e-6, `${box(ID).y}`);
  }
});

test('a card under the open details panel is panned out from under it', () => {
  const { canvas, card, zoomTo, place, box } = setup();
  zoomTo(1);
  const x = 1200 - box(ID).w - 5;
  place(ID, x, 100);
  card(ID).focus();
  near(box(ID).x, x); // closed panel: in view
  active = null;
  canvas.selectSingle('beta');
  card(ID).focus();
  near(box(ID).x + box(ID).w, 1200 - 420 - 12);
  near(box(ID).y, 100);
});

test('focus from a mouse press or drag does not move the map', () => {
  const { canvas, card, zoomTo, place } = setup();
  zoomTo(1);
  place(ID, -2000, 100);
  const before = canvas.getCamera();
  card(ID).byPress = true;
  card(ID).focus();
  assert.equal(active, card(ID));
  assert.deepEqual(canvas.getCamera(), before);
});

test('focus put back after a rebuild does not move the map', () => {
  const { canvas, model, card, zoomTo, place } = setup();
  zoomTo(1);
  card(ID).focus();
  place(ID, -2000, 100);
  const before = canvas.getCamera(), old = card(ID);
  const next = normalizeSnapshot(createDemoSnapshot());
  next.nodes.get(ID).status = model.nodes.get(ID).status === 'error' ? 'healthy' : 'error';
  canvas.setModel(next, false);
  assert.notEqual(card(ID), old, 'drawn again');
  assert.equal(active, card(ID), 'focus put back');
  assert.deepEqual(canvas.getCamera(), before);
  active = null; // the next focus by keyboard moves again
  card(ID).focus();
  assert.notDeepEqual(canvas.getCamera(), before);
});

test('focus handed back by a closing dialog does not move the map', () => {
  const { canvas, card, zoomTo, place } = setup();
  zoomTo(1);
  place(ID, -2000, 100);
  const before = canvas.getCamera();
  const input = new FakeNode('input');
  input.closest = sel => (sel === 'dialog' ? new FakeNode('dialog') : null);
  active = card(ID);
  card(ID).dispatch('focus', { relatedTarget: input });
  assert.deepEqual(canvas.getCamera(), before);
});

test('the window getting the focus back does not move the map; coming back by Tab does', () => {
  const { canvas, card, zoomTo, place } = setup();
  zoomTo(1);
  card(ID).focus();
  place(ID, -2000, 100);
  const before = canvas.getCamera();
  card(ID).dispatch('blur'); // the window loses the focus: the card stays the active element
  card(ID).dispatch('focus');
  assert.deepEqual(canvas.getCamera(), before);
  card(ID).dispatch('blur'); // again, and an update draws the card anew meanwhile, without a focus event
  const next = normalizeSnapshot(createDemoSnapshot());
  next.nodes.get(ID).status = next.nodes.get(ID).status === 'error' ? 'healthy' : 'error';
  const focus = FakeNode.prototype.focus;
  FakeNode.prototype.focus = function () { active = this; };
  try { canvas.setModel(next, false); } finally { FakeNode.prototype.focus = focus; }
  card(ID).dispatch('focus');
  assert.deepEqual(canvas.getCamera(), before);
  card('beta').focus();
  place(ID, -2000, 100);
  card(ID).focus();
  assert.notDeepEqual(canvas.getCamera(), before);
  card(ID).dispatch('blur'); // the window loses the focus, and the person comes back with a click elsewhere
  active = null;
  card(ID).dispatch('blur');
  place(ID, -2000, 100);
  const away = canvas.getCamera();
  card(ID).focus();
  assert.notDeepEqual(canvas.getCamera(), away);
});
