// An update that moves no card and changes no wire keeps the routes and label places on the map.
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import { normalizeSnapshot, belongsTo } from '../model.mjs';

// canvas.mjs gets a routing.mjs that counts its calls.
const calls = globalThis.routingCalls = { routeEdge: 0, placeEdgeLabel: 0, createRoutingContext: 0 };
const real = JSON.stringify(new URL('../routing.mjs', import.meta.url).href);
const counted = `import * as r from ${real};\nexport const { createPortPlan, sameRouting } = r;\n${Object.keys(calls)
  .map(name => `export const ${name} = (...args) => { globalThis.routingCalls.${name}++; return r.${name}(...args); };`).join('\n')}`;
registerHooks({
  resolve: (specifier, context, next) => (specifier === './routing.mjs' && context.parentURL?.endsWith('/canvas.mjs')
    ? { url: `data:text/javascript,${encodeURIComponent(counted)}`, shortCircuit: true } : next(specifier, context)),
});
const { createCanvas } = await import('../canvas.mjs');

// Only what canvas.mjs needs to draw a scene and drag a card.
class Node {
  constructor(tag) {
    Object.assign(this, { tagName: tag, attrs: {}, children: [], parentNode: null, style: {}, dataset: {}, text: '', listeners: {} });
    const names = new Set();
    this.classList = {
      add: (...c) => c.forEach(x => names.add(x)), remove: (...c) => c.forEach(x => names.delete(x)),
      contains: c => names.has(c), toggle: (c, on) => (on ? names.add(c) : names.delete(c)),
    };
  }
  set className(v) { this.classList.add(...v.split(' ')); }
  setAttribute(k, v) { this.attrs[k] = String(v); if (k === 'class') this.className = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; }
  set textContent(v) { this.text = String(v); this.children = []; }
  get textContent() { return this.text + this.children.map(c => c.textContent).join(''); }
  get firstChild() { return this.children[0] || null; }
  append(...kids) { for (const k of kids) { k.parentNode = this; this.children.push(k); } }
  replaceChildren(...kids) { this.children = []; this.append(...kids); }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  closest(sel) { for (let n = this; n; n = n.parentNode) if (n.classList.contains(sel.slice(1))) return n; return null; }
  setPointerCapture() {}
  releasePointerCapture() {}
  hasPointerCapture() { return false; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 1200, height: 800 }; }
}
const all = (node, pred, out = []) => {
  if (pred(node)) out.push(node);
  for (const c of node.children) all(c, pred, out);
  return out;
};

function draw(t) {
  const frames = [], names = ['document', 'window', 'requestAnimationFrame', 'cancelAnimationFrame', 'setTimeout', 'clearTimeout'];
  const before = names.map(k => [k, globalThis[k]]);
  Object.assign(globalThis, {
    document: { createElement: tag => new Node(tag), createElementNS: (_ns, tag) => new Node(tag) },
    window: { addEventListener() {}, removeEventListener() {} },
    requestAnimationFrame: cb => frames.push(cb), cancelAnimationFrame() {}, setTimeout: () => 1, clearTimeout() {},
  });
  t.after(() => { for (const [k, v] of before) globalThis[k] = v; });
  const rootEl = new Node('div');
  const canvas = createCanvas(rootEl, 't', { onZoomChange() {}, onSelectionChange() {} });
  const find = pred => all(rootEl, pred);
  const viewport = find(n => n.classList.contains('obs-viewport'))[0];
  const card = id => find(n => n.dataset.nodeId === id)[0];
  const drag = (id, dx, dy) => {
    for (const [type, x, y] of [['pointerdown', 100, 100], ['pointermove', 100 + dx, 100 + dy], ['pointerup', 100 + dx, 100 + dy]]) {
      const event = { type, target: card(id), pointerId: 1, button: 0, clientX: x, clientY: y, preventDefault() {}, stopPropagation() {} };
      for (const fn of viewport.listeners[type]) fn(event);
      for (const cb of frames.splice(0)) cb(0);
    }
  };
  /** Every wire's two paths and its label's place and width, by wire id. */
  const wires = () => {
    const out = {};
    for (const n of find(n => n.classList.contains('wire-base') || n.classList.contains('wire-flow'))) {
      if (n.classList.contains('wire-base')) out[n.dataset.edgeId] = { d: n.getAttribute('d') };
      else Object.values(out).at(-1).flow = n.getAttribute('d');
    }
    for (const n of find(n => n.classList.contains('wire-label'))) {
      Object.assign(out[n.attrs['data-edge-id']], { at: n.getAttribute('transform'), width: n.firstChild?.getAttribute('width') });
    }
    return out;
  };
  return { canvas, card, drag, wires };
}

function demo(change = () => {}) {
  const raw = createDemoSnapshot();
  const find = (n, id) => (n.id === id ? n : (n.children || []).map(k => find(k, id)).find(Boolean));
  change(raw, id => find(raw.root, id));
  return normalizeSnapshot(raw);
}
const STATUS = (raw, node) => { node('beta').status = 'error'; };
const SUBTITLE = (raw, node) => { node('beta').subtitle = '3 waiting'; };
const reset = () => { for (const k of Object.keys(calls)) calls[k] = 0; };
const NONE = { routeEdge: 0, placeEdgeLabel: 0, createRoutingContext: 0 };

/** `update` redraws the cards, routes nothing and leaves every wire and label as it was. */
function keeps(map, update) {
  const card = map.card('beta'), wires = map.wires();
  assert.ok(Object.values(wires).every(w => w.d && w.flow === w.d) && Object.values(wires).some(w => w.at));
  reset();
  update();
  assert.notEqual(map.card('beta'), card, 'the cards were drawn anew');
  assert.deepEqual(calls, NONE);
  assert.deepEqual(map.wires(), wires);
}

test('a changed status or subtitle routes no wire, also after a drag', (t) => {
  const map = draw(t);
  map.canvas.setModel(demo(), true);
  keeps(map, () => map.canvas.setModel(demo(STATUS), false));
  keeps(map, () => map.canvas.setModel(demo(SUBTITLE), false));
  const undragged = map.wires();
  map.drag('alpha.exec', 60, 30);
  map.drag('beta', -40, 25);
  map.drag('beta', 7, -3); // a place that is a sum of two moves
  assert.notDeepEqual(map.wires(), undragged);
  keeps(map, () => map.canvas.setModel(demo(STATUS), false));
  keeps(map, () => map.canvas.setModel(demo(), false)); // the same picture as at first, but dragged
  keeps(map, () => map.canvas.setModel(demo(SUBTITLE), false));
  keeps(map, () => {
    map.canvas.setShown(false);
    map.canvas.setModel(demo(), false);
    map.canvas.setModel(demo(STATUS), false);
    map.canvas.setShown(true);
  });
});

test('a drag after such an update routes around the cards of that update', (t) => {
  const map = draw(t);
  map.canvas.setModel(demo(), true);
  const next = demo(STATUS);
  map.canvas.setModel(next, false);
  const before = map.wires(), x = next.nodes.get('beta').x;
  reset();
  map.drag('beta', -80, 120);
  assert.notEqual(next.nodes.get('beta').x, x);
  assert.equal(calls.createRoutingContext, 0, 'the context is kept');
  assert.ok(calls.routeEdge > 0);
  const moved = next.edges.filter(e => belongsTo(next, e.source, 'beta') || belongsTo(next, e.target, 'beta'));
  assert.ok(moved.length > 0);
  for (const e of moved) assert.notEqual(map.wires()[e.id].d, before[e.id].d, e.id);
});

test('a moved or added card or wire is routed like on a fresh map', (t) => {
  const changes = {
    'added card': raw => { raw.root.children.push({ id: 'new', label: 'New' }); },
    'added wire': raw => { raw.edges.push({ ...raw.edges[0], id: 'new-wire' }); },
    'removed wire': raw => { raw.edges.pop(); },
    'changed label': raw => { raw.edges[0].label = 'a much longer label'; },
    'changed end': raw => { [raw.edges[0].source, raw.edges[0].target] = [raw.edges[0].target, raw.edges[0].source]; },
    'order of wires': raw => { raw.edges.reverse(); },
  };
  for (const [name, change] of Object.entries(changes)) {
    const fresh = draw(t);
    fresh.canvas.setModel(demo(change), true);
    const expected = fresh.wires();
    const map = draw(t);
    map.canvas.setModel(demo(), true);
    reset();
    map.canvas.setModel(demo(change), false);
    assert.equal(calls.createRoutingContext, 1, name);
    assert.equal(calls.routeEdge, Object.keys(expected).length, name);
    assert.deepEqual(map.wires(), expected, name);
  }
});

test('Reset Layout and a new scope route again', (t) => {
  const map = draw(t);
  map.canvas.setModel(demo(), true);
  const first = map.wires(), count = Object.keys(first).length;
  map.drag('beta', -80, 120);
  reset();
  map.canvas.resetLayout();
  assert.equal(calls.routeEdge, count);
  assert.deepEqual(map.wires(), first);
  reset();
  map.canvas.resetLayout(); // with nothing dragged
  assert.equal(calls.routeEdge, count);
  reset();
  map.canvas.setModel(demo(), true);
  assert.equal(calls.routeEdge, count);
  map.canvas.clear();
  reset();
  map.canvas.setModel(demo(), false);
  assert.equal(calls.routeEdge, count);
});
