import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot, belongsTo } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import { createPortPlan, createRoutingContext, routeEdge } from '../routing.mjs';

// ---------------------------------------------------------------------------
// Minimal SVG/DOM stub + fake rAF / timers. canvas.mjs touches `document`,
// `window`, `requestAnimationFrame`, `performance`, and (optionally)
// `ResizeObserver` as globals, so install them before importing the module.
// ---------------------------------------------------------------------------

class FakeClassList {
  constructor() { this.set = new Set(); }
  add(...c) { c.forEach(x => this.set.add(x)); }
  remove(...c) { c.forEach(x => this.set.delete(x)); }
  contains(c) { return this.set.has(c); }
  toggle(c, force) {
    const on = force === undefined ? !this.set.has(c) : !!force;
    if (on) this.set.add(c); else this.set.delete(c);
    return on;
  }
}

class FakeNode {
  constructor(tag) {
    this.tagName = tag;
    this.attrs = new Map();
    this.children = [];
    this.parentNode = null;
    this.listeners = new Map(); // type -> [{fn, capture}]
    this.classList = new FakeClassList();
    this.style = {};
    this.dataset = {};
    this.hidden = false;
    this._text = '';
    this.captured = new Set();
    this.rect = { left: 0, top: 0, width: 1200, height: 800 };
  }
  setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'class') this.className = String(v); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  set className(v) { this.classList = new FakeClassList(); String(v).split(/\s+/).filter(Boolean).forEach(c => this.classList.add(c)); }
  get className() { return [...this.classList.set].join(' '); }
  set textContent(v) { this._text = String(v); this.children = []; }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...kids) {
    for (const k of kids) {
      if (typeof k === 'string') continue;
      if (k.parentNode) k.parentNode.children = k.parentNode.children.filter(c => c !== k);
      k.parentNode = this; this.children.push(k);
    }
  }
  replaceChildren(...kids) {
    for (const c of this.children) c.parentNode = null;
    this.children = [];
    this.append(...kids);
  }
  remove() {
    if (this.parentNode) this.parentNode.children = this.parentNode.children.filter(c => c !== this);
    this.parentNode = null;
  }
  get firstChild() { return this.children[0] || null; }
  get childElementCount() { return this.children.length; }
  addEventListener(type, fn, opts) {
    const capture = opts === true || !!(opts && opts.capture);
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push({ fn, capture });
  }
  removeEventListener(type, fn) {
    const l = this.listeners.get(type);
    if (l) this.listeners.set(type, l.filter(x => x.fn !== fn));
  }
  closest(sel) {
    const cls = sel.startsWith('.') ? sel.slice(1) : null;
    for (let n = this; n; n = n.parentNode) if (cls && n.classList.contains(cls)) return n;
    return null;
  }
  getBoundingClientRect() { return { ...this.rect }; }
  setPointerCapture(id) { this.captured.add(id); }
  releasePointerCapture(id) { this.captured.delete(id); }
  hasPointerCapture(id) { return this.captured.has(id); }
  click() { return this.dispatch('click', {}); }
  /** Dispatch with capture-phase listeners first, then bubble to ancestors. */
  dispatch(type, init = {}) {
    const ev = {
      type, target: this, button: 0, shiftKey: false, metaKey: false, ctrlKey: false,
      defaultPrevented: false, stopped: false,
      preventDefault() { this.defaultPrevented = true; },
      stopPropagation() { this.stopped = true; },
      ...init,
    };
    const path = [];
    for (let n = this; n; n = n.parentNode) path.push(n);
    for (const n of [...path].reverse()) {
      for (const l of [...(n.listeners.get(type) || [])]) if (l.capture) l.fn.call(n, ev);
      if (ev.stopped) return ev;
    }
    for (const n of path) {
      ev.currentTarget = n;
      for (const l of [...(n.listeners.get(type) || [])]) if (!l.capture) l.fn.call(n, ev);
      if (ev.stopped) break;
    }
    return ev;
  }
}

const walk = (node, fn) => { fn(node); node.children.forEach(c => walk(c, fn)); };
const findAll = (root, pred) => { const out = []; walk(root, n => { if (pred(n)) out.push(n); }); return out; };

function installEnv() {
  const raf = { next: 1, pending: new Map(), cancelled: [] };
  const timers = { next: 1, pending: new Map(), cleared: [] };
  const winListeners = new Map();
  const win = {
    addEventListener(t, fn, opts) {
      if (!winListeners.has(t)) winListeners.set(t, []);
      winListeners.get(t).push({ fn, opts });
    },
    removeEventListener(t, fn) {
      winListeners.set(t, (winListeners.get(t) || []).filter(x => x.fn !== fn));
    },
  };
  const roInstances = [];
  class FakeResizeObserver {
    constructor(cb) { this.cb = cb; this.observed = []; this.disconnected = false; roInstances.push(this); }
    observe(el) { this.observed.push(el); }
    disconnect() { this.disconnected = true; }
  }
  let now = 0;
  const prev = {};
  const set = (k, v) => { prev[k] = Object.getOwnPropertyDescriptor(globalThis, k); Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true }); };
  set('document', {
    createElement: tag => new FakeNode(tag),
    createElementNS: (_ns, tag) => new FakeNode(tag),
  });
  set('window', win);
  set('requestAnimationFrame', cb => { const id = raf.next++; raf.pending.set(id, cb); return id; });
  set('cancelAnimationFrame', id => { raf.cancelled.push(id); raf.pending.delete(id); });
  set('setTimeout', cb => { const id = timers.next++; timers.pending.set(id, cb); return id; });
  set('clearTimeout', id => { timers.cleared.push(id); timers.pending.delete(id); });
  set('performance', { now: () => now });
  set('ResizeObserver', FakeResizeObserver);
  return {
    raf, timers, winListeners, roInstances,
    advance(ms) { now += ms; },
    /** Run every currently-pending rAF callback at the given timestamp. */
    flushRaf(ts = now) {
      const batch = [...raf.pending]; raf.pending.clear();
      for (const [, cb] of batch) cb(ts);
    },
    flushTimers() {
      const batch = [...timers.pending]; timers.pending.clear();
      for (const [, cb] of batch) cb();
    },
    restore() {
      for (const [k, d] of Object.entries(prev)) {
        if (d) Object.defineProperty(globalThis, k, d); else delete globalThis[k];
      }
    },
  };
}

// Import after the stub is available (canvas.mjs only touches globals lazily,
// but we install per-test anyway so each test gets clean rAF/listener state).
const { createCanvas } = await import('../canvas.mjs');

function setup(extra = {}) {
  const env = installEnv();
  const rootEl = new FakeNode('div');
  const log = { zoom: [], selection: [] };
  const callbacks = {
    onZoomChange: pct => log.zoom.push(pct),
    onSelectionChange: (ids, visible) => log.selection.push({ ids: new Set(ids), visible }),
    ...extra,
  };
  const canvas = createCanvas(rootEl, 't', callbacks);
  const viewport = findAll(rootEl, n => n.classList.contains('obs-viewport'))[0];
  const marquee = findAll(rootEl, n => n.classList.contains('obs-marquee'))[0];
  const resetBtn = findAll(rootEl, n => n.classList.contains('obs-reset-layout'))[0];
  const selPill = findAll(rootEl, n => n.classList.contains('obs-sel-pill'))[0];
  const nodeGroup = id => findAll(rootEl, n => n.dataset.nodeId === id)[0];
  const lastSel = () => log.selection.at(-1).ids;
  return { env, rootEl, canvas, viewport, marquee, resetBtn, selPill, nodeGroup, log, lastSel };
}

const freshModel = () => normalizeSnapshot(createDemoSnapshot());

/** The demo picture after `change` of its raw snapshot. */
function demoWith(change) {
  const raw = createDemoSnapshot();
  change(raw);
  return normalizeSnapshot(raw);
}
const rawNode = (raw, id) => {
  const find = n => (n.id === id ? n : (n.children || []).map(find).find(Boolean));
  return find(raw.root);
};
/** An update the map draws anew, and one it does not. */
const UPDATES = [
  ['redrawing', () => demoWith(raw => { rawNode(raw, 'beta').status = 'error'; })],
  ['unchanged', freshModel],
];

/** Run body with a fresh env, always restoring globals. */
function withCanvas(fn) {
  return async () => {
    const ctx = setup();
    try { await fn(ctx); } finally { ctx.env.restore(); }
  };
}

const ptr = (extra) => ({ pointerId: 1, button: 0, clientX: 0, clientY: 0, ...extra });

// ---------------------------------------------------------------------------
// Card text
// ---------------------------------------------------------------------------

const LONG = 'Install the tunnel helper to see your coglets, then restart the Runtime Host';
const textSnapshot = () => normalizeSnapshot({
  scope: 'text',
  root: { id: 'r', label: 'Root', children: [
    { id: 'long', label: `${LONG} title`, subtitle: `${LONG}\nsubtitle` },
    { id: 'short', label: 'Bridge', subtitle: 'Connected' },
    { id: 'group', label: 'Group', children: [{ id: 'inner', kind: 'group', label: 'Inner', children: [
      { id: 'parts', kind: 'coglet', label: 'Parts', subtitle: `${LONG} compact`, children: [
        { id: 'sub', label: `${LONG} part`, subtitle: `${LONG} part subtitle` },
      ] },
    ] }] },
  ] },
});
const cardOf = (node) => ({
  texts: node.children.flatMap(c => (c.tagName === 'text' ? [c] : c.tagName === 'g' && !c.dataset.nodeId ? c.children.filter(t => t.tagName === 'text') : [])),
  tooltip: node.children.find(c => c.classList.contains('frame')).children.find(c => c.tagName === 'title')?.textContent,
});

test('long card text is cut with an ellipsis and kept whole in the card tooltip', withCanvas(({ canvas, nodeGroup }) => {
  canvas.setModel(textSnapshot(), true);
  const long = cardOf(nodeGroup('long'));
  const [title, address, subtitle] = long.texts.map(t => t.textContent);
  assert.match(title, /^Install .*…$/);
  assert.match(subtitle, /^Install .*…$/);
  assert.match(address, /^….*RuntimeHosttitle$/, 'a cut address keeps its end');
  assert.ok(subtitle.length * 0.61 * 10.2 <= 248 - 24, subtitle);
  assert.ok(long.tooltip.includes(`${LONG} title`) && long.tooltip.includes(`${LONG}\nsubtitle`));
  assert.equal(nodeGroup('long').getAttribute('aria-label'), `${LONG} title, status unknown`);

  const short = cardOf(nodeGroup('short'));
  assert.deepEqual(short.texts.map(t => t.textContent), ['Bridge', 'Root.Bridge', 'Connected']);
  assert.equal(short.tooltip, undefined);

  const parts = cardOf(nodeGroup('parts'));
  assert.ok(parts.texts.some(t => t.getAttribute('y') === '56' && t.textContent.endsWith('…')), 'compact text');
  assert.ok(parts.tooltip.includes(`${LONG} compact`));

  const sub = cardOf(nodeGroup('sub'));
  assert.ok(sub.texts.every(t => t.textContent.endsWith('…')));
  const height = Number(nodeGroup('sub').children[0].getAttribute('height'));
  assert.ok(sub.texts.every(t => Number(t.getAttribute('y')) < height), 'inside the small card');
  assert.ok(sub.tooltip.includes(`${LONG} part subtitle`));
}));

test('card text is cut by its measured width where the browser can measure', withCanvas(({ canvas, nodeGroup }) => {
  // Every character 20 units wide: far more than the estimate.
  FakeNode.prototype.getComputedTextLength = function () { return this.textContent.length * 20; };
  FakeNode.prototype.getSubStringLength = function (_start, count) { return count * 20; };
  try {
    canvas.setModel(textSnapshot(), true);
    const [, , subtitle] = cardOf(nodeGroup('short')).texts;
    assert.equal(subtitle.textContent, 'Connected', '180 of 224 units');
    const cut = cardOf(nodeGroup('long')).texts[2].textContent;
    assert.equal(cut, `${LONG.slice(0, 10).trimEnd()}…`);
  } finally {
    delete FakeNode.prototype.getComputedTextLength;
    delete FakeNode.prototype.getSubStringLength;
  }
}));

// ---------------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------------

test('selectSingle selects one node and re-clicking the same node deselects it', withCanvas(({ canvas, lastSel, selPill, nodeGroup }) => {
  canvas.setModel(freshModel(), true);
  assert.equal(selPill.hidden, true);

  canvas.selectSingle('alpha');
  assert.deepEqual([...lastSel()], ['alpha']);
  assert.equal(selPill.hidden, false);
  assert.ok(nodeGroup('alpha').classList.contains('is-selected'));

  canvas.selectSingle('alpha'); // re-click deselects
  assert.equal(lastSel().size, 0);
  assert.equal(selPill.hidden, true);
  assert.ok(!nodeGroup('alpha').classList.contains('is-selected'));

  canvas.selectSingle('alpha');
  canvas.selectSingle('alpha.ctrl'); // different node replaces
  assert.deepEqual([...lastSel()], ['alpha.ctrl']);
}));

test('toggleMulti adds/removes nodes and marks them multi-selected; selectSingle on a multi-set collapses it', withCanvas(({ canvas, lastSel, nodeGroup }) => {
  canvas.setModel(freshModel(), true);
  canvas.toggleMulti('alpha');
  assert.ok(nodeGroup('alpha').classList.contains('is-selected'));
  canvas.toggleMulti('alpha.ctrl');
  assert.deepEqual([...lastSel()].sort(), ['alpha', 'alpha.ctrl']);
  assert.ok(nodeGroup('alpha').classList.contains('is-multi-selected'));
  assert.ok(!nodeGroup('alpha').classList.contains('is-selected'));

  canvas.toggleMulti('alpha'); // toggle off
  assert.deepEqual([...lastSel()], ['alpha.ctrl']);

  canvas.toggleMulti('alpha');
  // selectSingle on a member of a multi-selection replaces (not deselects)
  canvas.selectSingle('alpha');
  assert.deepEqual([...lastSel()], ['alpha']);
}));

test('clearSelection empties selection, hides the pill, and notifies', withCanvas(({ canvas, lastSel, selPill, log }) => {
  canvas.setModel(freshModel(), true);
  canvas.toggleMulti('alpha');
  canvas.toggleMulti('beta');
  const before = log.selection.length;
  canvas.clearSelection();
  assert.equal(log.selection.length, before + 1);
  assert.equal(lastSel().size, 0);
  assert.equal(selPill.hidden, true);
}));

test('selection is pruned on same-scope rebuild and cleared on new scope', withCanvas(({ canvas, lastSel }) => {
  canvas.setModel(freshModel(), true);
  canvas.toggleMulti('alpha');
  canvas.toggleMulti('alpha.ctrl');

  // Node vanished on refresh: drop alpha.ctrl (and its subtree/edges) from the raw snapshot.
  const raw = createDemoSnapshot();
  const alpha = raw.root.children.find(c => c.id === 'alpha');
  const gone = new Set();
  const collect = n => { gone.add(n.id); (n.children || []).forEach(collect); };
  collect(alpha.children.find(c => c.id === 'alpha.ctrl'));
  alpha.children = alpha.children.filter(c => c.id !== 'alpha.ctrl');
  raw.edges = raw.edges.filter(e => !gone.has(e.source) && !gone.has(e.target));
  const next = normalizeSnapshot(raw);
  assert.ok(!next.nodes.has('alpha.ctrl'));
  canvas.setModel(next, false);
  assert.deepEqual([...lastSel()], ['alpha'], 'missing ids pruned, survivors kept');

  canvas.setModel(freshModel(), false);
  assert.deepEqual([...lastSel()], ['alpha'], 'selection persists across same-scope rebuild');

  canvas.setModel(freshModel(), true);
  assert.equal(lastSel().size, 0, 'new scope clears selection');
}));

test('clicking a node group dispatches single vs multi select based on modifier keys', withCanvas(({ canvas, lastSel, nodeGroup }) => {
  canvas.setModel(freshModel(), true);
  nodeGroup('alpha').dispatch('click', {});
  assert.deepEqual([...lastSel()], ['alpha']);
  nodeGroup('alpha.ctrl').dispatch('click', { shiftKey: true });
  assert.deepEqual([...lastSel()].sort(), ['alpha', 'alpha.ctrl']);
  nodeGroup('beta').dispatch('click', { metaKey: true });
  assert.equal(lastSel().size, 3);
  nodeGroup('beta').dispatch('click', { ctrlKey: true });
  assert.equal(lastSel().size, 2);
}));

// ---------------------------------------------------------------------------
// Streams
// ---------------------------------------------------------------------------

test('toggleStream flips membership and returns the new active state; getActiveStreams returns a copy', withCanvas(({ canvas }) => {
  canvas.setModel(freshModel(), true);
  assert.deepEqual([...canvas.getActiveStreams()].sort(), ['data', 'patches', 'policy']);

  assert.equal(canvas.toggleStream('data'), false);
  assert.ok(!canvas.getActiveStreams().has('data'));
  assert.equal(canvas.toggleStream('data'), true);
  assert.ok(canvas.getActiveStreams().has('data'));
  assert.equal(canvas.toggleStream('exceptions'), true);
  assert.ok(canvas.getActiveStreams().has('exceptions'));

  const copy = canvas.getActiveStreams();
  copy.add('bogus');
  assert.ok(!canvas.getActiveStreams().has('bogus'), 'mutating the returned set does not affect canvas');
}));

test('toggleStream hides/shows wires of that stream', withCanvas(({ canvas, rootEl }) => {
  const model = freshModel();
  canvas.setModel(model, true);
  const dataEdge = model.edges.find(e => e.stream === 'data');
  const wire = () => findAll(rootEl, n => n.dataset.edgeId === dataEdge.id && n.classList.contains('wire-base'))[0];
  assert.ok(!wire().classList.contains('wire-hidden'));
  canvas.toggleStream('data');
  assert.ok(wire().classList.contains('wire-hidden'));
  canvas.toggleStream('data');
  assert.ok(!wire().classList.contains('wire-hidden'));
}));

// ---------------------------------------------------------------------------
// Camera fit
// ---------------------------------------------------------------------------

test('fitWholePicture fits the world into the viewport (non-animated) and centers it', withCanvas(({ canvas, log }) => {
  const model = freshModel();
  canvas.setModel(model, true); // new scope => fitWholePicture(false)
  const cam = canvas.getCamera();
  const expectedZ = Math.min((1200 - 64) / model.worldW, (800 - 64) / model.worldH);
  assert.ok(Math.abs(cam.z - expectedZ) < 1e-9, `z=${cam.z} expected ${expectedZ}`);
  assert.ok(Math.abs(cam.x - (1200 - model.worldW * cam.z) / 2) < 1e-9);
  assert.ok(Math.abs(cam.y - (800 - model.worldH * cam.z) / 2) < 1e-9);
  assert.equal(log.zoom.at(-1), Math.round(cam.z * 100));
}));

test('fitWholePicture zooms in to 4.5 at most, and out as far as the whole picture needs', withCanvas(({ canvas }) => {
  const huge = freshModel(); huge.worldW = 1e7; huge.worldH = 1e7;
  canvas.setModel(huge, true);
  assert.equal(canvas.getCamera().z, (800 - 64) / 1e7);

  const tiny = freshModel(); tiny.worldW = 10; tiny.worldH = 10;
  canvas.setModel(tiny, true);
  assert.equal(canvas.getCamera().z, 4.5);

  const mid = freshModel(); mid.worldW = 2000; mid.worldH = 1000;
  canvas.setModel(mid, true);
  const z = canvas.getCamera().z;
  assert.ok(z > 0.14 && z < 4.5);
}));

test('animated fitWholePicture tweens via rAF to the same target as the instant fit', withCanvas(({ canvas, env }) => {
  const model = freshModel();
  canvas.setModel(model, true);
  const target = canvas.getCamera();

  // Move the camera away via wheel, then animate back.
  canvas.fitWholePicture(false);
  env.advance(0);
  canvas.fitWholePicture(true);
  assert.equal(env.raf.pending.size, 1, 'animation scheduled');
  env.advance(1000);
  env.flushRaf(1000); // u clamps to 1 → final frame, no further rAF
  assert.equal(env.raf.pending.size, 0);
  const end = canvas.getCamera();
  assert.ok(Math.abs(end.z - target.z) < 1e-9 && Math.abs(end.x - target.x) < 1e-9 && Math.abs(end.y - target.y) < 1e-9);
}));

/** How far left and right the cards reach on the screen. */
function cardSpan(canvas, model) {
  const { x, z } = canvas.getCamera(), nodes = [...model.nodes.values()];
  return [Math.min(...nodes.map(n => x + n.x * z)), Math.max(...nodes.map(n => x + (n.x + n.w) * z))];
}

test('with a card selected, Fit puts every card left of the details panel', withCanvas(({ canvas, env }) => {
  const model = freshModel();
  canvas.setModel(model, true);
  const whole = canvas.getCamera(), panelLeft = 1200 - 420;
  assert.ok(cardSpan(canvas, model)[1] > panelLeft, 'the full width reaches under the panel');

  canvas.selectSingle('beta');
  assert.deepEqual(canvas.getCamera(), whole, 'selecting does not move the camera');
  for (const animate of [false, true]) {
    canvas.fitWholePicture(animate);
    env.advance(1000);
    env.flushRaf();
    const [left, right] = cardSpan(canvas, model);
    assert.ok(left >= 0 && right <= panelLeft, `${left} to ${right}`);
  }
  const fitted = canvas.getCamera();
  canvas.clearSelection();
  assert.deepEqual(canvas.getCamera(), fitted, 'deselecting does not move the camera');
  canvas.fitWholePicture();
  assert.deepEqual(canvas.getCamera(), whole, 'without a selection Fit uses the full width');
}));

test('an overview refit on resize keeps the panel free, also with several cards selected', async () => {
  const { env, canvas, viewport } = setup({ overview: true });
  try {
    const model = freshModel();
    canvas.setModel(model, true);
    canvas.toggleMulti('alpha');
    canvas.toggleMulti('beta');
    viewport.rect = { left: 0, top: 0, width: 1000, height: 800 };
    env.roInstances[0].cb();
    const [left, right] = cardSpan(canvas, model);
    assert.ok(left >= 0 && right <= 1000 - 420, `${left} to ${right}`);
  } finally { env.restore(); }
});

test('with a card selected, keys zoom out as far as Fit on a large map', withCanvas(({ canvas, env }) => {
  const huge = freshModel(); huge.worldW = 1e5; huge.worldH = 1e4;
  canvas.setModel(huge, true);
  canvas.selectSingle('beta');
  canvas.fitWholePicture();
  const { z } = canvas.getCamera();
  assert.equal(z, (1200 - 420 - 64) / 1e5);
  canvas.zoomBy(4);
  canvas.zoomBy(1e-3);
  env.flushRaf();
  assert.equal(canvas.getCamera().z, z);
}));

// ---------------------------------------------------------------------------
// Drag to move + reset layout
// ---------------------------------------------------------------------------

function dragNode(ctx, id, dx, dy, pointerId = 1) {
  const { viewport, nodeGroup, env } = ctx;
  const target = nodeGroup(id);
  viewport.dispatch('pointerdown', ptr({ target, clientX: 100, clientY: 100, pointerId }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 100 + dx, clientY: 100 + dy, pointerId }));
  env.flushRaf();
  viewport.dispatch('pointerup', ptr({ target, clientX: 100 + dx, clientY: 100 + dy, pointerId }));
}

test('dragging a node moves it (and its descendants) by dx/zoom and reveals Reset Layout', withCanvas((ctx) => {
  const { canvas, resetBtn } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const z = canvas.getCamera().z;
  const before = new Map([...model.nodes].map(([id, n]) => [id, { x: n.x, y: n.y }]));
  assert.equal(resetBtn.hidden, true);

  dragNode(ctx, 'alpha.exec', 60, 30);

  const dx = 60 / z, dy = 30 / z;
  for (const id of ['alpha.exec', 'alpha.wd', 'alpha.sw', 'alpha.wal']) {
    const n = model.nodes.get(id);
    assert.ok(Math.abs(n.x - (before.get(id).x + dx)) < 1e-6, `${id}.x`);
    assert.ok(Math.abs(n.y - (before.get(id).y + dy)) < 1e-6, `${id}.y`);
  }
  // Unrelated nodes (siblings, ancestors) stay put.
  for (const id of ['alpha.mgr', 'alpha.ctrl', 'alpha', 'beta']) {
    assert.equal(model.nodes.get(id).x, before.get(id).x, `${id} untouched`);
    assert.equal(model.nodes.get(id).y, before.get(id).y);
  }
  assert.equal(resetBtn.hidden, false);
}));

test('moved offsets are re-applied on same-scope rebuild and dropped on new scope', withCanvas((ctx) => {
  const { canvas, resetBtn } = ctx;
  canvas.setModel(freshModel(), true);
  const z = canvas.getCamera().z;
  dragNode(ctx, 'alpha.exec', 40, 0);

  const orig = freshModel().nodes.get('alpha.exec').x;
  const rebuilt = freshModel();
  canvas.setModel(rebuilt, false);
  assert.ok(Math.abs(rebuilt.nodes.get('alpha.exec').x - (orig + 40 / z)) < 1e-6, 'offset re-applied');
  assert.equal(resetBtn.hidden, false);

  const scoped = freshModel();
  canvas.setModel(scoped, true);
  assert.equal(scoped.nodes.get('alpha.exec').x, orig, 'offsets cleared for new scope');
  assert.equal(resetBtn.hidden, true);
}));

test('resetLayout restores default positions and hides the Reset button; the button click does the same', withCanvas((ctx) => {
  const { canvas, resetBtn } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const orig = { x: model.nodes.get('alpha.exec').x, y: model.nodes.get('alpha.exec').y };
  const origChild = { x: model.nodes.get('alpha.wd').x, y: model.nodes.get('alpha.wd').y };

  dragNode(ctx, 'alpha.exec', 80, 50);
  assert.notEqual(model.nodes.get('alpha.exec').x, orig.x);
  assert.equal(resetBtn.hidden, false);

  canvas.resetLayout();
  assert.equal(model.nodes.get('alpha.exec').x, orig.x);
  assert.equal(model.nodes.get('alpha.exec').y, orig.y);
  assert.equal(model.nodes.get('alpha.wd').x, origChild.x);
  assert.equal(model.nodes.get('alpha.wd').y, origChild.y);
  assert.equal(resetBtn.hidden, true);

  // Same via the button, and offsets really are cleared (rebuild doesn't re-offset).
  dragNode(ctx, 'alpha.exec', 80, 50);
  assert.equal(resetBtn.hidden, false);
  resetBtn.click();
  assert.equal(model.nodes.get('alpha.exec').x, orig.x);
  assert.equal(resetBtn.hidden, true);
  const rebuilt = freshModel();
  canvas.setModel(rebuilt, false);
  assert.equal(rebuilt.nodes.get('alpha.exec').x, orig.x);
  assert.equal(resetBtn.hidden, true);
}));

// ---------------------------------------------------------------------------
// Updates during a gesture
// ---------------------------------------------------------------------------

/** The demo picture without one node, its subtree and their wires. */
function modelWithout(id) {
  const raw = createDemoSnapshot();
  const gone = new Set();
  const collect = n => { gone.add(n.id); (n.children || []).forEach(collect); };
  const prune = n => {
    for (const c of n.children || []) if (c.id === id) collect(c); else prune(c);
    if (n.children) n.children = n.children.filter(c => c.id !== id);
  };
  prune(raw.root);
  raw.edges = raw.edges.filter(e => !gone.has(e.source) && !gone.has(e.target));
  const model = normalizeSnapshot(raw);
  assert.ok(gone.size && !model.nodes.has(id));
  return model;
}

function press(ctx, target, x, y, extra) {
  ctx.viewport.dispatch('pointerdown', ptr({ target, clientX: x, clientY: y, ...extra }));
}
function moveTo(ctx, x, y) {
  ctx.viewport.dispatch('pointermove', ptr({ target: ctx.viewport, clientX: x, clientY: y }));
}
function release(ctx, target, x, y, extra) {
  ctx.viewport.dispatch('pointerup', ptr({ target, clientX: x, clientY: y, ...extra }));
}

for (const [kind, update] of UPDATES) {
  test(`a pan goes on over a same-scope update (${kind})`, withCanvas((ctx) => {
    const { canvas, viewport, env } = ctx;
    canvas.setModel(freshModel(), true);
    const svg = viewport.children[0];
    const cam0 = canvas.getCamera();

    press(ctx, svg, 10, 10);
    moveTo(ctx, 40, 30);
    canvas.setModel(update(), false);
    assert.ok(viewport.captured.has(1) && viewport.classList.contains('panning'));
    moveTo(ctx, 70, 60);
    env.flushRaf();
    release(ctx, svg, 70, 60);

    assert.equal(canvas.getCamera().x, cam0.x + 60);
    assert.equal(canvas.getCamera().y, cam0.y + 50);
    assert.equal(viewport.captured.size, 0);
    assert.ok(!viewport.classList.contains('panning'));
  }));
}

for (const [kind, update] of UPDATES) {
  test(`a Shift-drag selection goes on over a same-scope update (${kind})`, withCanvas((ctx) => {
    const { canvas, viewport, marquee, lastSel } = ctx;
    canvas.setModel(freshModel(), true);
    const svg = viewport.children[0];

    press(ctx, svg, 0, 0, { shiftKey: true });
    moveTo(ctx, 600, 400);
    canvas.setModel(update(), false);
    assert.equal(marquee.style.display, 'block');
    moveTo(ctx, 1200, 800);
    release(ctx, svg, 1200, 800);

    assert.equal(marquee.style.display, 'none');
    assert.ok(lastSel().size >= 2, `selected ${[...lastSel()]}`);
  }));
}

for (const [kind, update] of UPDATES) {
  for (const flushed of [true, false]) {
    test(`a card drag goes on over a same-scope update and moves the card once (${kind}, move ${flushed ? 'drawn' : 'waiting for its frame'})`, withCanvas((ctx) => {
      const { canvas, viewport, nodeGroup, env } = ctx;
      canvas.setModel(freshModel(), true);
      const z = canvas.getCamera().z;

      press(ctx, nodeGroup('alpha.exec'), 100, 100);
      moveTo(ctx, 160, 130);
      if (flushed) env.flushRaf();
      canvas.setModel(update(), false);
      moveTo(ctx, 190, 150);
      env.flushRaf();
      const next = update();
      canvas.setModel(next, false);
      release(ctx, nodeGroup('alpha.exec'), 190, 150);

      for (const id of ['alpha.exec', 'alpha.wd']) {
        const from = freshModel().nodes.get(id), to = next.nodes.get(id);
        assert.ok(Math.abs(to.x - (from.x + 90 / z)) < 1e-6, `${id}.x`);
        assert.ok(Math.abs(to.y - (from.y + 50 / z)) < 1e-6, `${id}.y`);
      }
      assert.equal(next.nodes.get('alpha.mgr').x, freshModel().nodes.get('alpha.mgr').x);
      assert.equal(viewport.captured.size, 0);
    }));
  }
}

test('a new scope cancels each gesture', withCanvas((ctx) => {
  const { canvas, viewport, marquee, nodeGroup, env, lastSel } = ctx;
  canvas.setModel(freshModel(), true);
  const gestures = [
    [() => viewport.children[0], {}],
    [() => viewport.children[0], { shiftKey: true }],
    [() => nodeGroup('alpha'), {}],
  ];
  for (const [target, extra] of gestures) {
    press(ctx, target(), 0, 0, extra);
    moveTo(ctx, 600, 400);
    const next = freshModel();
    canvas.setModel(next, true);
    const cam = canvas.getCamera();
    assert.equal(viewport.captured.size, 0);
    assert.ok(!viewport.classList.contains('panning') && !viewport.classList.contains('marqueeing'));
    assert.equal(marquee.style.display, 'none');
    moveTo(ctx, 900, 700);
    env.flushRaf();
    release(ctx, viewport.children[0], 900, 700);
    assert.deepEqual(canvas.getCamera(), cam);
    assert.equal(next.nodes.get('alpha').x, freshModel().nodes.get('alpha').x);
    assert.equal(lastSel().size, 0);
  }
}));

test('a card drag ends when its node is gone from the update', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup, env, resetBtn } = ctx;
  canvas.setModel(freshModel(), true);

  press(ctx, nodeGroup('alpha.exec'), 100, 100);
  moveTo(ctx, 160, 130);
  canvas.setModel(modelWithout('alpha.exec'), false);
  assert.equal(env.raf.pending.size, 0, 'the waiting move is dropped');
  assert.equal(viewport.captured.size, 0);
  assert.ok(!viewport.classList.contains('panning'));
  moveTo(ctx, 190, 150);
  release(ctx, viewport.children[0], 190, 150);
  assert.equal(resetBtn.hidden, true);
}));

test('hiding the map and Reset Layout still cancel a gesture', withCanvas((ctx) => {
  const { canvas, viewport } = ctx;
  canvas.setModel(freshModel(), true);
  for (const stop of [() => { canvas.setShown(false); canvas.setShown(true); }, () => canvas.resetLayout()]) {
    press(ctx, viewport.children[0], 0, 0);
    moveTo(ctx, 50, 50);
    stop();
    assert.equal(viewport.captured.size, 0);
    assert.ok(!viewport.classList.contains('panning'));
  }
}));

test('a press whose release was never seen does not turn into a pan without a button', withCanvas(({ canvas, viewport }) => {
  canvas.setModel(freshModel(), true);
  const svg = viewport.children[0];
  viewport.dispatch('pointerdown', ptr({ target: svg, clientX: 1, clientY: 1 }));
  canvas.setModel(freshModel(), false);
  viewport.dispatch('pointermove', ptr({ target: svg, buttons: 0, clientX: 90, clientY: 90 }));
  assert.equal(viewport.captured.size, 0);
  assert.ok(!viewport.classList.contains('panning'));
}));

test('a press and release on a card with an update in between selects it', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup, env, lastSel, log } = ctx;
  canvas.setModel(freshModel(), true);
  let failed = false;
  const click = (id, extra, on = id) => {
    press(ctx, nodeGroup(id), 100, 100, extra);
    const card = nodeGroup(id);
    failed = !failed; // each update draws the map anew
    canvas.setModel(failed ? UPDATES[0][1]() : freshModel(), false);
    assert.notEqual(nodeGroup(id), card);
    release(ctx, on ? nodeGroup(on) : viewport.children[0], 101, 100, extra);
    env.flushTimers();
  };

  click('alpha');
  assert.deepEqual([...lastSel()], ['alpha']);
  assert.ok(nodeGroup('alpha').classList.contains('is-selected'), 'on the new card');
  click('beta', { shiftKey: true });
  assert.deepEqual([...lastSel()].sort(), ['alpha', 'beta']);

  // Released where the card no longer is: the selection stays as it was.
  const before = [...lastSel()];
  click('alpha', {}, null);
  click('alpha', {}, 'beta');
  assert.deepEqual([...lastSel()], before);

  // Without an update, the browser's click does the selecting, not the release.
  const count = log.selection.length;
  press(ctx, nodeGroup('alpha'), 100, 100);
  release(ctx, nodeGroup('alpha'), 100, 100);
  assert.equal(log.selection.length, count);
}));

// ---------------------------------------------------------------------------
// Updates that change nothing on the map
// ---------------------------------------------------------------------------

/** Every element of the map and the small map, and the breadcrumb buttons. */
const drawn = ({ rootEl }) => findAll(rootEl, n => ['obs-canvas', 'obs-minimap', 'obs-breadcrumbs']
  .some(c => n.classList.contains(c))).flatMap(top => findAll(top, n => n !== top));
const sameElements = (a, b) => a.length === b.length && a.every((n, i) => n === b[i]);

test('an update of stats alone keeps the elements and breadcrumb buttons, and holds the new model', withCanvas((ctx) => {
  const { canvas, rootEl, nodeGroup, lastSel } = ctx;
  canvas.setModel(freshModel(), true);
  canvas.selectSingle('alpha.exec');
  const before = drawn(ctx);
  assert.ok(before.some(n => n.tagName === 'button'), 'breadcrumbs are drawn');

  const next = demoWith(raw => { rawNode(raw, 'alpha.exec').stats = { at: 2, cpuSeconds: 7 }; });
  canvas.setModel(next, false);
  assert.ok(sameElements(drawn(ctx), before));
  assert.deepEqual([...lastSel()], ['alpha.exec']);
  assert.ok(nodeGroup('alpha.exec').classList.contains('is-selected'));

  // A drag moves the nodes of the new model, on the same elements.
  const z = canvas.getCamera().z, x = next.nodes.get('alpha.exec').x;
  const card = nodeGroup('alpha.exec');
  dragNode(ctx, 'alpha.exec', 60, 0);
  assert.ok(Math.abs(next.nodes.get('alpha.exec').x - (x + 60 / z)) < 1e-6);
  assert.equal(nodeGroup('alpha.exec'), card);

  // The dragged place is kept by the next such update, again without drawing.
  const moved = card.getAttribute('transform'), elements = drawn(ctx);
  const later = freshModel();
  canvas.setModel(later, false);
  assert.ok(sameElements(drawn(ctx), elements));
  assert.equal(card.getAttribute('transform'), moved);
  assert.ok(Math.abs(later.nodes.get('alpha.exec').x - (x + 60 / z)) < 1e-6);
  assert.equal(findAll(rootEl, n => n.classList.contains('obs-reset-layout'))[0].hidden, false);
}));

test('an unchanged update does no routing work; the next drag reroutes around the current cards', withCanvas((ctx) => {
  const { canvas, rootEl, nodeGroup } = ctx;
  canvas.setModel(freshModel(), true);
  dragNode(ctx, 'alpha.exec', 60, 30);

  // Only a routing context reads the children of a held model's cards.
  const next = freshModel(), get = next.childrenMap.get.bind(next.childrenMap);
  let reads = 0;
  next.childrenMap.get = id => { reads++; return get(id); };
  const card = nodeGroup('alpha.exec');
  canvas.setModel(next, false);
  assert.equal(nodeGroup('alpha.exec'), card, 'nothing was drawn');
  assert.equal(reads, 0);

  dragNode(ctx, 'beta', -80, 120);
  assert.ok(reads > 0, 'the drag built the context');
  const moved = next.edges.filter(e => belongsTo(next, e.source, 'beta') || belongsTo(next, e.target, 'beta'));
  assert.ok(moved.length > 0);
  // The expected routes know where both dragged cards are now.
  const ports = createPortPlan(next), context = createRoutingContext(next);
  for (const edge of moved) {
    const [wire] = findAll(rootEl, n => n.classList.contains('wire-base') && n.dataset.edgeId === edge.id);
    assert.equal(wire.getAttribute('d'), routeEdge(next, edge, ports.get(edge.id), context).d, edge.id);
  }
}));

test('an update that changes what is drawn redraws, and keeps dragged places', withCanvas((ctx) => {
  const { canvas, nodeGroup } = ctx;
  canvas.setModel(freshModel(), true);
  dragNode(ctx, 'alpha.exec', 60, 0);
  const changes = {
    status: raw => { rawNode(raw, 'beta').status = 'error'; },
    label: raw => { rawNode(raw, 'beta').label = 'Renamed'; },
    subtitle: raw => { rawNode(raw, 'beta').subtitle = 'new words'; },
    load: raw => { rawNode(raw, 'beta').load = { tokensPerMin: 1, runsPerMin: 2 }; },
    edge: raw => { raw.edges[0].active = !raw.edges[0].active; },
    removed: raw => { raw.edges.pop(); },
  };
  for (const [name, change] of Object.entries(changes)) {
    canvas.setModel(freshModel(), false);
    const card = nodeGroup('alpha.exec'), place = card.getAttribute('transform');
    canvas.setModel(demoWith(change), false);
    assert.notEqual(nodeGroup('alpha.exec'), card, name);
    assert.equal(nodeGroup('alpha.exec').getAttribute('transform'), place, name);
  }
}));

test('a changed card badge redraws, the same badge does not', async () => {
  let value = null;
  const ctx = setup({ cardBadges: () => [{ type: 'kv', items: [['n', value]] }] });
  try {
    const { canvas, nodeGroup } = ctx;
    canvas.setModel(freshModel(), true);
    let card = nodeGroup('alpha');
    canvas.setModel(freshModel(), false);
    assert.equal(nodeGroup('alpha'), card);
    for (value of [1, NaN]) {
      canvas.setModel(freshModel(), false);
      assert.notEqual(nodeGroup('alpha'), card, String(value));
      card = nodeGroup('alpha');
    }
  } finally { ctx.env.restore(); }
});

test('after clear() or a new scope the same picture is drawn anew; a hidden map keeps its elements', withCanvas((ctx) => {
  const { canvas, nodeGroup } = ctx;
  canvas.setModel(freshModel(), true);
  let card = nodeGroup('alpha');
  canvas.setShown(false);
  canvas.setModel(freshModel(), false);
  canvas.setShown(true);
  assert.equal(nodeGroup('alpha'), card);
  canvas.setModel(freshModel(), true);
  assert.notEqual(nodeGroup('alpha'), card);
  canvas.clear();
  canvas.setModel(freshModel(), false);
  assert.ok(nodeGroup('alpha'));

  // Reset Layout draws what a hidden map holds; the next update is compared with that.
  canvas.setShown(false);
  canvas.setModel(UPDATES[0][1](), false);
  canvas.resetLayout();
  canvas.setModel(freshModel(), false);
  canvas.setShown(true);
  assert.match(nodeGroup('beta').getAttribute('aria-label'), /status attention$/);
}));

// ---------------------------------------------------------------------------
// Failures inside a card
// ---------------------------------------------------------------------------

const nested = (statuses, folderStatus = 'idle') => normalizeSnapshot({
  scope: 'failed',
  root: { id: 'r', label: 'Root', status: 'healthy', children: [
    { id: 'cloud', kind: 'group', label: 'Cloud', status: folderStatus, children: [
      { id: 'team', kind: 'group', label: 'Team', status: 'idle', children: statuses.map((status, i) => (
        { id: `k${i}`, kind: 'coglet', label: `w${i}`, status })) },
    ] },
    { id: 'calm', kind: 'group', label: 'Calm', status: 'idle', children: [{ id: 'c', label: 'c', status: 'running' }] },
  ] },
});
const markOf = (node) => {
  const frame = node.children[0];
  return {
    label: node.getAttribute('aria-label'), stroke: frame.getAttribute('stroke'), dash: frame.getAttribute('stroke-dasharray'),
    tooltips: frame.children.map(c => c.textContent),
  };
};

test('a nested failure marks every card above it, and the mark clears with it', withCanvas(({ canvas, nodeGroup }) => {
  const calm = (label) => ({ label, stroke: 'var(--card-stroke)', dash: null, tooltips: [] });
  const marked = (label, count) => ({ label: `${label}, ${count} failed inside`, stroke: 'var(--card-stroke-err)', dash: null, tooltips: [`${count} failed inside`] });
  const above = { r: 'Root, status healthy', cloud: 'Cloud, status idle', team: 'Team, status idle' };
  const check = (count) => {
    for (const [id, label] of Object.entries(above)) assert.deepEqual(markOf(nodeGroup(id)), count ? marked(label, count) : calm(label), id);
    assert.deepEqual(markOf(nodeGroup('calm')), calm('Calm, status idle'));
  };
  canvas.setModel(nested(['running', 'running', 'running']), true);
  check(0);
  canvas.setModel(nested(['faulted', 'running', 'running']), false);
  check(1);
  assert.equal(markOf(nodeGroup('k0')).label, 'w0, status faulted', 'the failed card itself has nothing inside');
  canvas.setModel(nested(['faulted', 'error', 'degraded']), false);
  check(3);
  canvas.setModel(nested(['running', 'stopped', 'attention']), false);
  check(0);
}));

test('a failure inside takes the place of an amber border, and joins the tooltip of cut text', withCanvas(({ canvas, nodeGroup }) => {
  canvas.setModel(nested(['running'], 'paused'), true);
  assert.equal(markOf(nodeGroup('cloud')).stroke, 'var(--card-stroke-attn)');
  assert.equal(markOf(nodeGroup('cloud')).dash, '6 4');
  canvas.setModel(nested(['error'], 'paused'), false);
  assert.deepEqual(markOf(nodeGroup('cloud')), { label: 'Cloud, status paused, 1 failed inside', stroke: 'var(--card-stroke-err)', dash: null, tooltips: ['1 failed inside'] });

  const long = 'Cloud '.repeat(60).trim();
  canvas.setModel(normalizeSnapshot({ scope: 'cut', root: { id: 'r', label: long, children: [{ id: 'k', label: 'k', status: 'error' }] } }), true);
  const { tooltips } = markOf(nodeGroup('r'));
  assert.equal(tooltips.length, 1);
  assert.ok(tooltips[0].startsWith(long) && tooltips[0].endsWith('\n1 failed inside'), tooltips[0]);
}));

test('the small map marks a depth-1 card that failed or holds a failure, until it recovers', withCanvas(({ canvas, rootEl }) => {
  const map = findAll(rootEl, n => n.classList.contains('obs-minimap'))[0].children[0];
  const model = (cloud, deep, root = 'healthy') => normalizeSnapshot({
    scope: 'map',
    root: { id: 'r', label: 'Root', status: root, children: [
      { id: 'cloud', kind: 'group', label: 'Cloud', status: cloud, children: [
        { id: 'team', kind: 'group', label: 'Team', children: [{ id: 'k', label: 'k', status: deep }] },
      ] },
      { id: 'calm', label: 'Calm', status: 'paused' },
    ] },
    externals: [{ id: 'ext', label: 'Ext', status: cloud }],
  });
  /** The paint of the root, cloud, calm and external rectangles. */
  const paint = (next) => {
    canvas.setModel(next, false);
    const rects = map.children.slice(0, -1); // the last one is the view
    const ids = [...next.nodes.values()].filter(n => n.depth <= 1).map(n => n.id);
    assert.equal(rects.length, ids.length);
    return Object.fromEntries(ids.map((id, i) => [id,
      ['stroke', 'stroke-width', 'vector-effect'].map(a => rects[i].getAttribute(a))]));
  };
  const plain = ['var(--minimap-stroke)', '8', null];
  const failed = ['var(--card-stroke-err)', '3', 'non-scaling-stroke'];
  const calm = { r: plain, cloud: plain, calm: plain, ext: plain };
  assert.deepEqual(paint(model('idle', 'running')), calm);
  for (const status of ['error', 'faulted', 'degraded']) {
    assert.deepEqual(paint(model(status, 'running')), { ...calm, cloud: failed, ext: failed }, `${status} itself`);
    assert.deepEqual(paint(model('idle', status)), { ...calm, cloud: failed }, `${status} inside`);
    assert.deepEqual(paint(model('idle', 'running')), calm, `recovered from ${status}`);
  }
  assert.deepEqual(paint(model('idle', 'running', 'error')), calm, 'only depth 1 is marked');
}));

// ---------------------------------------------------------------------------
// Drag threshold / click suppression
// ---------------------------------------------------------------------------

test('pointer movement under 4px is not a drag: no capture, no node move, no click suppression', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup, resetBtn, env } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const x0 = model.nodes.get('alpha').x;
  const target = nodeGroup('alpha');

  viewport.dispatch('pointerdown', ptr({ target, clientX: 50, clientY: 50 }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 52, clientY: 52 })); // hypot ≈ 2.83 < 4
  viewport.dispatch('pointermove', ptr({ target, clientX: 53, clientY: 50 })); // 3 < 4
  assert.equal(viewport.captured.size, 0);
  assert.ok(!viewport.classList.contains('panning'));
  assert.equal(env.raf.pending.size, 0);
  viewport.dispatch('pointerup', ptr({ target, clientX: 53, clientY: 50 }));
  assert.equal(model.nodes.get('alpha').x, x0);
  assert.equal(resetBtn.hidden, true);
  assert.equal(env.timers.pending.size, 0, 'no suppress-click reset timer scheduled');

  // The ensuing click still reaches the node and selects it.
  nodeGroup('alpha').dispatch('click', {});
  assert.deepEqual([...ctx.lastSel()], ['alpha']);
}));

test('movement of >= 4px starts a drag with pointer capture, and the following click is suppressed once', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup, env, log } = ctx;
  canvas.setModel(freshModel(), true);
  const target = nodeGroup('alpha');
  const selEvents = log.selection.length;

  viewport.dispatch('pointerdown', ptr({ target, clientX: 50, clientY: 50 }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 54, clientY: 50 })); // exactly 4 → drag
  assert.ok(viewport.captured.has(1), 'pointer captured');
  assert.ok(viewport.classList.contains('panning'));
  viewport.dispatch('pointerup', ptr({ target, clientX: 54, clientY: 50 }));
  assert.ok(!viewport.classList.contains('panning'));
  assert.equal(viewport.captured.size, 0, 'capture released');

  // First click after a drag is swallowed by the capture-phase listener.
  const ev = nodeGroup('alpha').dispatch('click', {});
  assert.ok(ev.stopped);
  assert.equal(log.selection.length, selEvents, 'click did not change selection');

  // Suppression is one-shot: next click goes through.
  nodeGroup('alpha').dispatch('click', {});
  assert.deepEqual([...ctx.lastSel()], ['alpha']);

  // And the 0ms timer also clears the flag if no click arrived.
  viewport.dispatch('pointerdown', ptr({ target, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 10, clientY: 0 }));
  viewport.dispatch('pointerup', ptr({ target, clientX: 10, clientY: 0 }));
  env.flushTimers();
  nodeGroup('beta').dispatch('click', {});
  assert.deepEqual([...ctx.lastSel()], ['beta']);
}));

test('panning on empty canvas moves the camera; a plain click on empty svg clears selection', withCanvas((ctx) => {
  const { canvas, viewport, env } = ctx;
  canvas.setModel(freshModel(), true);
  const svg = viewport.children[0];
  const cam0 = canvas.getCamera();

  viewport.dispatch('pointerdown', ptr({ target: svg, clientX: 10, clientY: 10 }));
  viewport.dispatch('pointermove', ptr({ target: svg, clientX: 40, clientY: 30 }));
  env.flushRaf();
  viewport.dispatch('pointerup', ptr({ target: svg, clientX: 40, clientY: 30 }));
  const cam1 = canvas.getCamera();
  assert.equal(cam1.x, cam0.x + 30);
  assert.equal(cam1.y, cam0.y + 20);
  assert.equal(cam1.z, cam0.z);

  canvas.selectSingle('alpha');
  assert.equal(ctx.lastSel().size, 1);
  viewport.dispatch('pointerdown', ptr({ target: svg, clientX: 10, clientY: 10 }));
  viewport.dispatch('pointerup', ptr({ target: svg, clientX: 10, clientY: 10 }));
  assert.equal(ctx.lastSel().size, 0);
}));

test('pointer events from other pointers or non-primary buttons are ignored', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup } = ctx;
  canvas.setModel(freshModel(), true);
  const target = nodeGroup('alpha');
  const cam0 = canvas.getCamera();

  viewport.dispatch('pointerdown', ptr({ target, button: 2, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 50, clientY: 50 }));
  assert.equal(viewport.captured.size, 0);

  viewport.dispatch('pointerdown', ptr({ target, pointerId: 1, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target, pointerId: 2, clientX: 50, clientY: 50 }));
  assert.equal(viewport.captured.size, 0, 'other pointer id ignored');
  viewport.dispatch('pointerup', ptr({ target, pointerId: 1, clientX: 0, clientY: 0 }));
  assert.deepEqual(canvas.getCamera(), cam0);
}));

// ---------------------------------------------------------------------------
// Lifecycle: clear() / destroy()
// ---------------------------------------------------------------------------

test('clear() cancels an in-flight node-drag rAF and animation rAF, resets layout state, and empties the scene', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup, env, resetBtn, rootEl, selPill } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  dragNode(ctx, 'alpha.exec', 30, 30);
  assert.equal(resetBtn.hidden, false);
  canvas.selectSingle('alpha');

  // Start a drag (pending node rAF) and an animated fit (anim rAF).
  const target = nodeGroup('alpha.exec');
  viewport.dispatch('pointerdown', ptr({ target, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 20, clientY: 0 }));
  canvas.fitWholePicture(true);
  const pendingIds = [...env.raf.pending.keys()];
  assert.ok(pendingIds.length >= 2, 'drag rAF and animation rAF both pending');

  canvas.clear();
  for (const id of pendingIds) assert.ok(env.raf.cancelled.includes(id), `rAF ${id} cancelled`);
  assert.equal(env.raf.pending.size, 0);
  assert.equal(resetBtn.hidden, true);
  assert.equal(selPill.hidden, true);
  assert.equal(viewport.captured.size, 0);
  assert.equal(findAll(rootEl, n => n.dataset.nodeId).length, 0, 'scene nodes removed');

  // After clear, pointer interaction is inert (model === null).
  viewport.dispatch('pointerdown', ptr({ target: viewport, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target: viewport, clientX: 50, clientY: 0 }));
  assert.equal(env.raf.pending.size, 0);
  assert.doesNotThrow(() => canvas.fitWholePicture(true));
  assert.equal(env.raf.pending.size, 0);
}));

test('destroy() cancels rAFs/timers, disconnects ResizeObserver, removes window listeners and detaches DOM', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup, env, rootEl } = ctx;
  canvas.setModel(freshModel(), true);

  // window listeners registered at creation
  assert.equal(env.winListeners.get('resize').length, 1);
  assert.equal(env.winListeners.get('scroll').length, 1);
  assert.equal(env.roInstances.length, 1);
  assert.equal(env.roInstances[0].observed[0], viewport);

  // Pending camera rAF (via wheel), interact timer, and animation rAF.
  viewport.dispatch('wheel', { clientX: 100, clientY: 100, deltaY: -50 });
  assert.ok(viewport.classList.contains('interacting') || rootEl.classList.contains('interacting'));
  assert.equal(env.timers.pending.size, 1, 'interact timer pending');
  canvas.fitWholePicture(true);
  const pendingIds = [...env.raf.pending.keys()];
  assert.ok(pendingIds.length >= 1);
  // an in-flight node drag too
  const target = nodeGroup('alpha.exec');
  viewport.dispatch('pointerdown', ptr({ target, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target, clientX: 20, clientY: 0 }));
  const dragRaf = [...env.raf.pending.keys()].filter(id => !pendingIds.includes(id));
  pendingIds.push(...dragRaf);

  canvas.destroy();

  for (const id of pendingIds) assert.ok(env.raf.cancelled.includes(id), `rAF ${id} cancelled`);
  assert.equal(env.raf.pending.size, 0, 'no rAF left pending');
  assert.equal(env.timers.pending.size, 0, 'interact timer cleared');
  assert.ok(env.timers.cleared.length >= 1, 'clearTimeout called for the interact timer');
  assert.equal(env.roInstances[0].disconnected, true);
  assert.equal(env.winListeners.get('resize').length, 0, 'resize listener removed');
  assert.equal(env.winListeners.get('scroll').length, 0, 'scroll listener removed');
  assert.equal(viewport.parentNode, null);
  assert.equal(rootEl.children.length, 0, 'hud, marquee, viewport and minimap detached');
  assert.equal(viewport.captured.size, 0);
}));

test('destroy() on an idle canvas is safe and cancels nothing spurious', withCanvas(({ canvas, env, rootEl }) => {
  assert.doesNotThrow(() => canvas.destroy());
  assert.equal(env.raf.cancelled.length, 0);
  assert.equal(rootEl.children.length, 0);
  assert.equal(env.winListeners.get('resize').length, 0);
}));
