import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// Showing the map brings the one selected card into view (the Table's Map button).

class FakeNode {
  constructor(tag) {
    Object.assign(this, { tagName: tag, children: [], parentNode: null, listeners: new Map(), style: {}, dataset: {} });
    const set = new Set();
    this.classList = {
      add: (...c) => c.forEach(x => set.add(x)), remove: (...c) => c.forEach(x => set.delete(x)),
      contains: c => set.has(c), toggle: (c, on) => (on ? set.add(c) : set.delete(c)),
    };
  }
  set className(v) { String(v).split(/\s+/).filter(Boolean).forEach(c => this.classList.add(c)); }
  setAttribute(k, v) { (this.attrs ??= new Map()).set(k, String(v)); if (k === 'class') this.className = v; }
  getAttribute(k) { return this.attrs?.get(k) ?? null; }
  append(...kids) { for (const k of kids) if (typeof k !== 'string') { k.parentNode = this; this.children.push(k); } }
  replaceChildren(...kids) { this.children = []; this.append(...kids); }
  remove() {}
  get firstChild() { return this.children[0] || null; }
  get childElementCount() { return this.children.length; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 1200, height: 800 }; }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) || []), fn]); }
  removeEventListener() {}
  dispatch(type, init) {
    for (const fn of this.listeners.get(type) || []) fn({ type, target: this, button: 0, preventDefault() {}, ...init });
  }
}

let frames = [];
Object.assign(globalThis, {
  document: { createElement: tag => new FakeNode(tag), createElementNS: (_, tag) => new FakeNode(tag) },
  window: { addEventListener() {}, removeEventListener() {} },
  requestAnimationFrame: fn => frames.push(fn),
  cancelAnimationFrame() {},
});
const { createCanvas } = await import('../canvas.mjs');

const find = (node, pred) => (pred(node) ? node : node.children.reduce((hit, c) => hit || find(c, pred), null));

function setup(callbacks = {}) {
  const rootEl = new FakeNode('div');
  const canvas = createCanvas(rootEl, 'r', { onZoomChange() {}, onSelectionChange() {}, ...callbacks });
  const viewport = find(rootEl, n => n.classList.contains('obs-viewport'));
  const model = normalizeSnapshot(createDemoSnapshot());
  canvas.setModel(model, true);
  const nodes = [...model.nodes.values()];
  const compact = nodes.find(n => model.nodes.get(n.parentId)?._lod2Container).id;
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
  const box = id => {
    const c = canvas.getCamera(), n = model.nodes.get(id);
    return { x: c.x + n.x * c.z, y: c.y + n.y * c.z, w: n.w * c.z, h: n.h * c.z };
  };
  /** As the console does: the table is up, rows are selected there, then Map is pressed. */
  const viaTable = async (...ids) => {
    canvas.setShown(false);
    canvas.clearSelection();
    for (const id of ids) canvas.toggleMulti(id);
    canvas.setShown(true);
    await null;
  };
  return { canvas, model, compact, zoomTo, place, box, viaTable };
}

/** Whole, and left of the details (420 wide by default). */
const assertClear = b => assert.ok(b.x >= 0 && b.y >= 0 && b.x + b.w <= 1200 - 420 && b.y + b.h <= 800, JSON.stringify(b));
const ID = 'alpha.ctrl';

test('an off-screen card, or one under the details, is panned into view at the same zoom', async () => {
  const { canvas, zoomTo, place, box, viaTable } = setup();
  zoomTo(1);
  for (const at of [[-2000, 100], [3000, 100], [100, -900], [100, 2000], [1200 - 200, 100]]) {
    place(ID, ...at);
    await viaTable(ID);
    assertClear(box(ID));
    assert.equal(canvas.getCamera().z, 1);
  }
});

test('a card already in view, or filling all of it, leaves the camera where it is', async () => {
  const { canvas, zoomTo, place, viaTable } = setup();
  zoomTo(1);
  place(ID, 20, 100); // a wide card: further right it would be under the details
  let before = canvas.getCamera();
  await viaTable(ID);
  assert.deepEqual(canvas.getCamera(), before);
  zoomTo(5);
  place(ID, -100, -100);
  before = canvas.getCamera();
  await viaTable(ID);
  assert.deepEqual(canvas.getCamera(), before);
});

test('no selection or several leave the camera where it is', async () => {
  const { canvas, compact, zoomTo, place, viaTable } = setup();
  zoomTo(1);
  place(ID, -2000, 100);
  const before = canvas.getCamera();
  await viaTable();
  await viaTable(ID, compact);
  assert.deepEqual(canvas.getCamera(), before);
});

test('a card in a compact container is zoomed to where it is drawn, and no further', async () => {
  const { canvas, compact, zoomTo, box, viaTable } = setup();
  zoomTo(0.3);
  await viaTable(compact);
  assert.equal(canvas.getCamera().z, 2.25);
  assertClear(box(compact));
  zoomTo(3);
  await viaTable(compact);
  assert.equal(canvas.getCamera().z, 3);
  assertClear(box(compact));
});

test('a card inside a top container is zoomed in only from where its container is closed', async () => {
  const { canvas, zoomTo, place, box, viaTable } = setup();
  zoomTo(0.3);
  await viaTable(ID);
  assert.ok(canvas.getCamera().z >= 0.62 && canvas.getCamera().z <= 1.5, `${canvas.getCamera().z}`);
  assertClear(box(ID));
  zoomTo(0.55);
  place(ID, 100, 100);
  const before = canvas.getCamera();
  await viaTable(ID);
  assert.deepEqual(canvas.getCamera(), before);
});

test('a top container, and any card of an overview outside compact ones, needs no zoom', async () => {
  const top = setup();
  top.zoomTo(0.3);
  await top.viaTable('alpha');
  assert.ok(Math.abs(top.canvas.getCamera().z - 0.3) < 1e-9);
  const overview = setup({ overview: true });
  overview.zoomTo(0.3);
  await overview.viaTable(ID);
  assert.ok(Math.abs(overview.canvas.getCamera().z - 0.3) < 1e-9);
});

test('a selected card that the drawn map does not have leaves the camera where it is', async () => {
  const { canvas, viaTable } = setup();
  const before = canvas.getCamera();
  await viaTable('not.on.the.map');
  assert.deepEqual(canvas.getCamera(), before);
});

test('Zoom Inside, which shows the map and zooms at once, glides from where the camera was', async () => {
  const { canvas, zoomTo, place } = setup();
  zoomTo(1);
  place(ID, -2000, 100);
  const before = canvas.getCamera();
  canvas.setShown(false);
  canvas.selectOnly(ID);
  canvas.setShown(true);
  frames = [];
  canvas.zoomToNode(ID);
  await null;
  frames[0](0); // the first frame of the glide is its start
  assert.deepEqual(canvas.getCamera(), before);
});
