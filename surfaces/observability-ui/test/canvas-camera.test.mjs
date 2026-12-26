import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// ---------------------------------------------------------------------------
// Camera / marquee / LOD / minimap tests for canvas.mjs.
//
// The FakeNode / installEnv / setup / withCanvas helpers below are copied from
// canvas.test.mjs (that file is intentionally not edited) and extended only
// where needed: getBoundingClientRect is configurable per node via `.rect`
// (already the case) so the minimap card and viewport can be given distinct
// rects.
//
// Observability notes (what the stub can / cannot see):
//  - LOD opacity is written with setAttribute('opacity', ...) on the lod
//    groups; display / pointer-events are written to `style`.
//  - Frustum culling is observable through `style.display` on the lod1 / lod2
//    interior groups.
//  - The marquee element is a plain div whose `style` is inspected directly.
//  - The minimap viewport rect is the LAST child of the minimap <svg>.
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
  const env = {};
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
  class FakeResizeObserver {
    constructor(cb) { this.cb = cb; env.resize = cb; }
    observe() {}
    disconnect() {}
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
  return Object.assign(env, {
    raf, timers,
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
  });
}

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
  const minimapCard = findAll(rootEl, n => n.classList.contains('obs-minimap'))[0];
  const minimapSvg = minimapCard.children[0];
  const worldRoot = viewport.children[0].children[1]; // svg -> [defs, worldRoot]
  const nodeGroup = id => findAll(rootEl, n => n.dataset.nodeId === id)[0];
  const lastSel = () => log.selection.at(-1).ids;
  return { env, rootEl, canvas, viewport, marquee, minimapCard, minimapSvg, worldRoot, nodeGroup, log, lastSel };
}

const freshModel = () => normalizeSnapshot(createDemoSnapshot());

function withCanvas(fn, extra) {
  return async () => {
    const ctx = setup(extra);
    try { await fn(ctx); } finally { ctx.env.restore(); }
  };
}

const ptr = (extra) => ({ pointerId: 1, button: 0, clientX: 0, clientY: 0, ...extra });
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) <= eps, `${a} !~ ${b}`);

/** Set the camera exactly. A real wheel can't land on arbitrary values, so
 *  use the minimap-free route: instant fitBox is not exposed either. We use
 *  wheel + pan to reach a target; for exact z we solve the wheel factor. */
function setZoom(ctx, z, mx = 0, my = 0) {
  const { viewport, env, canvas } = ctx;
  // Wheel deltaY is clamped to +-120 per event, so step until we reach z.
  for (let i = 0; i < 200; i++) {
    const cur = canvas.getCamera().z;
    if (Math.abs(cur - z) < 1e-12) break;
    const want = Math.log(z / cur) / -0.0022; // deltaY needed for exact ratio
    viewport.dispatch('wheel', { clientX: mx, clientY: my, deltaY: Math.max(-120, Math.min(120, want)) });
  }
  env.flushRaf();
  return canvas.getCamera();
}

/** Pan so the camera x/y equal the given values (z unchanged). A pan only starts after a
 *  4px drag, so tiny deltas are reached by first dragging away by 50px and then to the target. */
function panTo(ctx, x, y) {
  const { viewport, canvas, env } = ctx;
  const svg = viewport.children[0];
  const c = canvas.getCamera();
  viewport.dispatch('pointerdown', ptr({ target: svg, clientX: 500, clientY: 500 }));
  viewport.dispatch('pointermove', ptr({ target: svg, clientX: 550, clientY: 550 })); // starts the drag
  viewport.dispatch('pointermove', ptr({ target: svg, clientX: 500 + (x - c.x), clientY: 500 + (y - c.y) }));
  env.flushRaf();
  viewport.dispatch('pointerup', ptr({ target: svg, clientX: 500 + (x - c.x), clientY: 500 + (y - c.y) }));
  env.flushTimers();
}

/** The two `g` children of a container node that are not the node-box frame stuff:
 *  for depth-1 containers these are [lod0, lod1]; for _lod2Container coglets [compact, lod2]. */
function lodPair(nodeGroup, id) {
  const gs = nodeGroup(id).children.filter(c => c.tagName === 'g');
  assert.ok(gs.length >= 2, `${id} has lod groups`);
  return { first: gs[0], second: gs[1] };
}

// ---------------------------------------------------------------------------
// (1) Wheel zoom
// ---------------------------------------------------------------------------

test('wheel deltaY -50 multiplies z by exp(50*0.0022), keeps the world point under the cursor fixed, and preventDefault is called', withCanvas((ctx) => {
  const { canvas, viewport } = ctx;
  canvas.setModel(freshModel(), true);
  const c0 = canvas.getCamera();
  const mx = 300, my = 200;
  const ev = viewport.dispatch('wheel', { clientX: mx, clientY: my, deltaY: -50 });
  assert.equal(ev.defaultPrevented, true);
  const ratio = Math.exp(50 * 0.0022);
  const c1 = canvas.getCamera(); // getCamera reflects state immediately (applied to DOM on next rAF)
  near(c1.z, c0.z * ratio);
  near(c1.x, mx - (mx - c0.x) * ratio);
  near(c1.y, my - (my - c0.y) * ratio);
  // World point under cursor is invariant.
  near((mx - c1.x) / c1.z, (mx - c0.x) / c0.z, 1e-9);
  near((my - c1.y) / c1.z, (my - c0.y) / c0.z, 1e-9);
}));

test('wheel anchor accounts for the cached viewport left/top offset', withCanvas((ctx) => {
  const { canvas, viewport } = ctx;
  viewport.rect = { left: 100, top: 50, width: 1200, height: 800 };
  canvas.setModel(freshModel(), true); // setModel refreshes the cached rect
  const c0 = canvas.getCamera();
  viewport.dispatch('wheel', { clientX: 400, clientY: 250, deltaY: -100 });
  const c1 = canvas.getCamera();
  const mx = 300, my = 200, ratio = c1.z / c0.z;
  near(c1.x, mx - (mx - c0.x) * ratio);
  near(c1.y, my - (my - c0.y) * ratio);
}));

test('wheel deltaY is clamped to +-120 before the factor is computed', withCanvas((ctx) => {
  const { canvas, viewport } = ctx;
  canvas.setModel(freshModel(), true);
  const z0 = canvas.getCamera().z;
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: -5000 });
  const zIn = canvas.getCamera().z;
  near(zIn / z0, Math.exp(120 * 0.0022));
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: 5000 });
  near(canvas.getCamera().z, z0, 1e-9); // +120 exactly undoes -120
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: 120 });
  const zOut120 = canvas.getCamera().z;
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: -120 });
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: 99999 });
  near(canvas.getCamera().z, zOut120, 1e-9);
}));

test('wheel zoom clamps z to [0.14, 5.5] (fitWholePicture clamps to 4.5 -- the asymmetry is intentional/pinned)', withCanvas((ctx) => {
  const { canvas, viewport } = ctx;
  canvas.setModel(freshModel(), true);
  for (let i = 0; i < 100; i++) viewport.dispatch('wheel', { clientX: 10, clientY: 10, deltaY: -120 });
  // NOTE: wheel upper bound is 5.5 whereas fitBox/fitWholePicture caps at 4.5;
  // pin the current behaviour rather than unify it.
  assert.equal(canvas.getCamera().z, 5.5);
  for (let i = 0; i < 200; i++) viewport.dispatch('wheel', { clientX: 10, clientY: 10, deltaY: 120 });
  assert.equal(canvas.getCamera().z, 0.14);
}));

test('wheel before setModel and after clear() is a no-op without preventDefault', withCanvas((ctx) => {
  const { canvas, viewport, env } = ctx;
  let ev = viewport.dispatch('wheel', { clientX: 5, clientY: 5, deltaY: -100 });
  assert.equal(ev.defaultPrevented, false);
  assert.equal(env.raf.pending.size, 0);
  assert.equal(env.timers.pending.size, 0, 'no interacting timer');
  const c0 = canvas.getCamera();

  canvas.setModel(freshModel(), true);
  canvas.clear();
  const c1 = canvas.getCamera();
  ev = viewport.dispatch('wheel', { clientX: 5, clientY: 5, deltaY: -100 });
  assert.equal(ev.defaultPrevented, false);
  assert.deepEqual(canvas.getCamera(), c1);
  assert.equal(env.raf.pending.size, 0);
  assert.equal(c0.z, 0.35, 'initial camera untouched before any model');
}));

test('wheel camera application is rAF-coalesced: three wheel events then one flush write worldRoot transform once', withCanvas((ctx) => {
  const { canvas, viewport, env, worldRoot } = ctx;
  canvas.setModel(freshModel(), true);
  const writes = [];
  const orig = worldRoot.setAttribute.bind(worldRoot);
  worldRoot.setAttribute = (k, v) => { if (k === 'transform') writes.push(v); orig(k, v); };
  const before = worldRoot.getAttribute('transform');

  for (let i = 0; i < 3; i++) viewport.dispatch('wheel', { clientX: 100, clientY: 100, deltaY: -40 });
  assert.equal(env.raf.pending.size, 1, 'single rAF scheduled for three wheels');
  assert.equal(writes.length, 0, 'transform not written until the frame flushes');
  assert.equal(worldRoot.getAttribute('transform'), before);

  env.flushRaf();
  assert.equal(writes.length, 1);
  const c = canvas.getCamera();
  assert.equal(writes[0], `translate(${c.x.toFixed(2)} ${c.y.toFixed(2)}) scale(${c.z.toFixed(4)})`);
  assert.equal(env.raf.pending.size, 0);
}));

// ---------------------------------------------------------------------------
// (1b) Trackpad pinch (WebKit gesture events)
// ---------------------------------------------------------------------------

test('pinch zooms by the scale since gesturestart around the pointer, with preventDefault', withCanvas(({ canvas, viewport, env, worldRoot }) => {
  viewport.rect = { left: 100, top: 50, width: 1200, height: 800 };
  canvas.setModel(freshModel(), true);
  const c0 = canvas.getCamera();
  const at = { clientX: 400, clientY: 250 }, mx = 300, my = 200;
  assert.equal(viewport.dispatch('gesturestart', { ...at, scale: 1 }).defaultPrevented, true);
  assert.deepEqual(canvas.getCamera(), c0);
  for (const scale of [1.2, 1.5, 0.8]) { // not compounded from one event to the next
    assert.equal(viewport.dispatch('gesturechange', { ...at, scale }).defaultPrevented, true);
    const c = canvas.getCamera();
    near(c.z, c0.z * scale);
    near((mx - c.x) / c.z, (mx - c0.x) / c0.z);
    near((my - c.y) / c.z, (my - c0.y) / c0.z);
  }
  env.flushRaf();
  const c1 = canvas.getCamera();
  assert.equal(worldRoot.getAttribute('transform'), `translate(${c1.x.toFixed(2)} ${c1.y.toFixed(2)}) scale(${c1.z.toFixed(4)})`);
  assert.equal(viewport.dispatch('gestureend', { ...at, scale: 0.8 }).defaultPrevented, true);
  assert.deepEqual(canvas.getCamera(), c1);
  viewport.dispatch('gesturestart', { ...at, scale: 1 }); // the next pinch starts from here
  viewport.dispatch('gesturechange', { ...at, scale: 2 });
  near(canvas.getCamera().z, c1.z * 2);
}));

test('pinch zoom stays within [0.14, 5.5]', withCanvas(({ canvas, viewport }) => {
  canvas.setModel(freshModel(), true);
  viewport.dispatch('gesturestart', { clientX: 10, clientY: 10, scale: 1 });
  viewport.dispatch('gesturechange', { clientX: 10, clientY: 10, scale: 1000 });
  assert.equal(canvas.getCamera().z, 5.5);
  viewport.dispatch('gesturechange', { clientX: 10, clientY: 10, scale: 0.0001 });
  assert.equal(canvas.getCamera().z, 0.14);
}));

// A picture that fits a 1200x800 view only at 0.0568, below the lowest zoom of a small one.
const large = () => Object.assign(freshModel(), { worldW: 20000, worldH: 6000 });
const wheelBy = ({ viewport }, deltaY) => viewport.dispatch('wheel', { clientX: 10, clientY: 10, deltaY });
const fitZ = (w = 1200) => (w - 64) / 20000;

test('after Fit on a large map, wheel, pinch and keys go on from there and out no further', withCanvas((ctx) => {
  const { canvas, viewport } = ctx;
  canvas.setModel(large(), true);
  const z = () => canvas.getCamera().z;
  near(z(), fitZ());
  wheelBy(ctx, -50);
  near(z(), fitZ() * Math.exp(50 * 0.0022));
  wheelBy(ctx, 50);
  near(z(), fitZ());
  wheelBy(ctx, 120);
  near(z(), fitZ());
  canvas.zoomBy(1.25);
  near(z(), fitZ() * 1.25);
  canvas.zoomBy(0.1);
  near(z(), fitZ());
  viewport.dispatch('gesturestart', { clientX: 10, clientY: 10, scale: 1 });
  viewport.dispatch('gesturechange', { clientX: 10, clientY: 10, scale: 1.5 });
  near(z(), fitZ() * 1.5);
  viewport.dispatch('gesturechange', { clientX: 10, clientY: 10, scale: 0.01 });
  near(z(), fitZ());
}));

test('the small map keeps the zoom of Fit on a large map', withCanvas(({ canvas, minimapCard }) => {
  canvas.setModel(large(), true);
  minimapCard.rect = { left: 0, top: 0, width: 300, height: 100 };
  minimapCard.dispatch('pointerdown', ptr({ clientX: 20, clientY: 20 }));
  near(canvas.getCamera().z, fitZ());
}));

test('a camera further out than the floor, after the window grew, does not jump in', withCanvas((ctx) => {
  const { canvas, viewport, env } = ctx;
  viewport.rect = { left: 0, top: 0, width: 600, height: 800 };
  canvas.setModel(large(), true);
  viewport.rect = { left: 0, top: 0, width: 1200, height: 800 };
  env.resize(); // without overview nothing refits
  const z = () => canvas.getCamera().z;
  near(z(), fitZ(600));
  wheelBy(ctx, 50);
  near(z(), fitZ(600));
  wheelBy(ctx, -50);
  near(z(), fitZ(600) * Math.exp(50 * 0.0022));
}));

test('zooming to one card goes no further out than 14%', withCanvas(({ canvas, env }) => {
  const model = large();
  Object.assign(model.nodes.get('alpha'), { w: 20000 });
  canvas.setModel(model, true);
  canvas.zoomToNode('alpha');
  env.advance(1000);
  env.flushRaf(1000);
  assert.equal(canvas.getCamera().z, 0.14);
}));

test('a wheel event during a pinch does not zoom again; it zooms after gestureend or a press', withCanvas(({ canvas, viewport }) => {
  canvas.setModel(freshModel(), true);
  const svg = viewport.children[0];
  const wheel = () => viewport.dispatch('wheel', { clientX: 5, clientY: 5, deltaY: -50, ctrlKey: true });
  const zooms = () => { const z = canvas.getCamera().z; wheel(); return canvas.getCamera().z > z; };
  viewport.dispatch('gesturestart', { clientX: 5, clientY: 5, scale: 1 });
  viewport.dispatch('gesturechange', { clientX: 5, clientY: 5, scale: 1.1 });
  const c = canvas.getCamera();
  assert.equal(wheel().defaultPrevented, true);
  assert.deepEqual(canvas.getCamera(), c);
  viewport.dispatch('gestureend', { clientX: 5, clientY: 5, scale: 1.1 });
  assert.ok(zooms());
  viewport.dispatch('gesturestart', { clientX: 5, clientY: 5, scale: 1 }); // its end never comes
  viewport.dispatch('pointerdown', ptr({ target: svg }));
  assert.ok(zooms());
}));

test('pinch ends a pan and a running zoom animation, and does nothing without a model', withCanvas(({ canvas, viewport, env }) => {
  let ev = viewport.dispatch('gesturestart', { clientX: 5, clientY: 5, scale: 1 });
  assert.equal(ev.defaultPrevented, false);
  canvas.setModel(freshModel(), true);
  canvas.zoomToNode('beta');
  const svg = viewport.children[0];
  viewport.dispatch('pointerdown', ptr({ target: svg, clientX: 0, clientY: 0 }));
  viewport.dispatch('gesturestart', { clientX: 5, clientY: 5, scale: 1 });
  viewport.dispatch('gesturechange', { clientX: 5, clientY: 5, scale: 1.5 });
  const c = canvas.getCamera();
  viewport.dispatch('pointermove', ptr({ target: svg, buttons: 1, clientX: 80, clientY: 80 }));
  env.advance(1000);
  env.flushRaf(1000);
  assert.deepEqual(canvas.getCamera(), c);
  canvas.clear();
  ev = viewport.dispatch('gesturechange', { clientX: 5, clientY: 5, scale: 2 });
  assert.equal(ev.defaultPrevented, false);
  assert.deepEqual(canvas.getCamera(), c);
}));

// ---------------------------------------------------------------------------
// (2) onZoomChange
// ---------------------------------------------------------------------------

test('onZoomChange fires with round(z*100) only when the rounded percent changes', withCanvas((ctx) => {
  const { canvas, viewport, env, log } = ctx;
  canvas.setModel(freshModel(), true);
  setZoom(ctx, 1.0); // exactly 100%
  assert.equal(log.zoom.at(-1), 100);

  const n = log.zoom.length;
  // Two sub-1% steps (factor exp(0.0022*1) ~ +0.22% each): 100.22 -> 100.44 both round to 100.
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: -1 });
  env.flushRaf();
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: -1 });
  env.flushRaf();
  assert.equal(log.zoom.length, n, 'no callback while the rounded percent is unchanged');

  // A big step changes the percent -> exactly one callback with the new value.
  viewport.dispatch('wheel', { clientX: 0, clientY: 0, deltaY: -50 });
  env.flushRaf();
  assert.equal(log.zoom.length, n + 1);
  assert.equal(log.zoom.at(-1), Math.round(canvas.getCamera().z * 100));
  assert.notEqual(log.zoom.at(-1), 100);

  // Re-applying an unchanged camera does not re-fire.
  env.flushRaf();
  assert.equal(log.zoom.length, n + 1);
}));

// ---------------------------------------------------------------------------
// (3) LOD thresholds
// ---------------------------------------------------------------------------

test('LOD0/LOD1: z<=0.42 shows summaries and hides+disables interiors; z>=0.62 swaps them', withCanvas((ctx) => {
  const { canvas, nodeGroup } = ctx;
  canvas.setModel(freshModel(), true);
  const { first: lod0, second: lod1 } = lodPair(nodeGroup, 'alpha'); // depth-1 coglet container

  setZoom(ctx, 0.3);
  assert.equal(lod0.style.display, '');
  near(Number(lod0.getAttribute('opacity')), 1);
  assert.equal(Number(lod1.getAttribute('opacity')), 0);
  assert.equal(lod1.style.pointerEvents, 'none');

  setZoom(ctx, 0.42);
  near(Number(lod0.getAttribute('opacity')), 1);
  assert.equal(Number(lod1.getAttribute('opacity')), 0);

  // Mid-fade: smoothstep(0.42,0.62,0.52) = 0.5 -> both partially visible, pe still 'none' (t1 !> 0.45 only at > .45)
  setZoom(ctx, 0.52);
  near(Number(lod1.getAttribute('opacity')), 0.5, 1e-3);
  near(Number(lod0.getAttribute('opacity')), 0.5, 1e-3);
  assert.equal(lod1.style.pointerEvents, 'auto', 't1=0.5 > 0.45');

  // t1 just under 0.45: z where smoothstep = 0.4 -> z ~ 0.42 + 0.2*0.4 ~ 0.5; use 0.49 (u=.35 -> t~.282)
  setZoom(ctx, 0.49);
  assert.ok(Number(lod1.getAttribute('opacity')) < 0.45);
  assert.equal(lod1.style.pointerEvents, 'none');

  setZoom(ctx, 0.62);
  assert.equal(lod0.style.display, 'none');
  assert.equal(Number(lod1.getAttribute('opacity')), 1);
  assert.equal(lod1.style.pointerEvents, 'auto');

  setZoom(ctx, 1.0);
  assert.equal(lod0.style.display, 'none');
  assert.equal(Number(lod1.getAttribute('opacity')), 1);

  // And back out again restores the summaries.
  setZoom(ctx, 0.3);
  assert.equal(lod0.style.display, '');
}));

test('LOD1/LOD2: z>=2.25 hides the compact face and shows the grid with pointer-events auto (t2>0.5)', withCanvas((ctx) => {
  const { canvas, nodeGroup } = ctx;
  const model = freshModel();
  assert.equal(model.nodes.get('alpha.exec')._lod2Container, true, 'demo has a _lod2Container coglet');
  canvas.setModel(model, true);
  const { first: compact, second: lod2 } = lodPair(nodeGroup, 'alpha.exec');

  setZoom(ctx, 1.0);
  assert.equal(compact.style.display, '');
  near(Number(compact.getAttribute('opacity')), 1);
  assert.equal(Number(lod2.getAttribute('opacity')), 0);
  assert.equal(lod2.style.pointerEvents, 'none');

  setZoom(ctx, 1.65);
  assert.equal(Number(lod2.getAttribute('opacity')), 0);

  // Midpoint z=1.95: t2 = 0.5 exactly -> pe 'auto' requires t2 > 0.5, so still 'none'.
  setZoom(ctx, 1.95);
  near(Number(lod2.getAttribute('opacity')), 0.5, 1e-3);
  assert.equal(lod2.style.pointerEvents, 'none');

  setZoom(ctx, 2.1);
  assert.ok(Number(lod2.getAttribute('opacity')) > 0.5);
  assert.equal(lod2.style.pointerEvents, 'auto');

  setZoom(ctx, 2.25);
  assert.equal(compact.style.display, 'none');
  assert.equal(Number(lod2.getAttribute('opacity')), 1);
  assert.equal(lod2.style.pointerEvents, 'auto');

  setZoom(ctx, 1.0);
  assert.equal(compact.style.display, '');
}));

test('LOD works for a fixture with a freshly built _lod2Container coglet (structure-based lookup)', withCanvas((ctx) => {
  const { canvas, nodeGroup } = ctx;
  const model = freshModel();
  const lod2Ids = [...model.nodes.values()].filter(n => n._lod2Container).map(n => n.id);
  assert.ok(lod2Ids.length >= 2);
  canvas.setModel(model, true);
  setZoom(ctx, 3);
  for (const id of lod2Ids) {
    const { first, second } = lodPair(nodeGroup, id);
    assert.equal(first.style.display, 'none', `${id} compact hidden`);
    assert.equal(Number(second.getAttribute('opacity')), 1);
  }
}));

// ---------------------------------------------------------------------------
// (4) Frustum culling
// ---------------------------------------------------------------------------

test('frustum culling hides an off-screen depth-1 interior and restores it when panned back', withCanvas((ctx) => {
  const { canvas, nodeGroup, viewport } = ctx;
  const model = freshModel();
  viewport.rect = { left: 0, top: 0, width: 600, height: 400 }; // small viewport: beta (x=1508) is far off-screen when alpha is framed
  canvas.setModel(model, true);
  const alpha = model.nodes.get('alpha'), beta = model.nodes.get('beta');
  const alphaInterior = lodPair(nodeGroup, 'alpha').second;
  const betaInterior = lodPair(nodeGroup, 'beta').second;

  // Zoom to 1.0 (t1 = 1). Pan so alpha's top-left sits near the viewport origin;
  // beta starts at world x=1508 => screen x=924 > 600 + 80 margin => culled.
  setZoom(ctx, 1.0);
  panTo(ctx, -alpha.x + 20, -alpha.y + 20);
  assert.equal(alphaInterior.style.display, '', 'on-screen interior visible');
  assert.equal(betaInterior.style.display, 'none', 'off-screen interior culled');

  // Pan so beta's left edge sits at screen x=0: alpha's right edge (world 1420) lands at
  // screen x = 1420 - 1508 = -88, which is past the 80 margin => alpha is culled.
  panTo(ctx, -beta.x, -beta.y + 20);
  assert.equal(betaInterior.style.display, '');
  assert.equal(alphaInterior.style.display, 'none');

  // Pan back restores alpha and culls beta again.
  panTo(ctx, -alpha.x + 20, -alpha.y + 20);
  assert.equal(alphaInterior.style.display, '');
  assert.equal(betaInterior.style.display, 'none');
}));

test('frustum culling uses an 80 world-unit margin and never shows interiors while t1 is ~0', withCanvas((ctx) => {
  const { canvas, nodeGroup } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const alpha = model.nodes.get('alpha');
  const interior = lodPair(nodeGroup, 'alpha').second;

  // Zoomed out (t1 = 0): culled even though alpha is on screen.
  setZoom(ctx, 0.3);
  assert.equal(interior.style.display, 'none');

  setZoom(ctx, 1.0);
  // Visible iff alpha.x + alpha.w >= -cam.x/z - 80. At z=1, cam.x = -(right + 80) puts the
  // right edge exactly on the boundary (>= => still visible); one more unit left is culled.
  const right = alpha.x + alpha.w;
  panTo(ctx, -(right + 80), 0);
  assert.equal(canvas.getCamera().x, -(right + 80));
  assert.equal(interior.style.display, '', 'right edge exactly on the margin is visible (>=)');
  panTo(ctx, -(right + 81), 0);
  assert.equal(interior.style.display, 'none', 'one unit past the margin is culled');
}));

// ---------------------------------------------------------------------------
// (5) Marquee
// ---------------------------------------------------------------------------

/** World rect -> client coordinates under the current camera + cached viewport. */
function toClient(ctx, wx, wy, vp = { left: 0, top: 0 }) {
  const c = ctx.canvas.getCamera();
  return { x: vp.left + c.x + wx * c.z, y: vp.top + c.y + wy * c.z };
}

function marqueeDrag(ctx, a, b, extra = {}) {
  const { viewport } = ctx;
  const svg = viewport.children[0];
  viewport.dispatch('pointerdown', ptr({ target: svg, shiftKey: true, clientX: a.x, clientY: a.y }));
  viewport.dispatch('pointermove', ptr({ target: svg, shiftKey: true, clientX: b.x, clientY: b.y }));
  if (extra.end === 'cancel') return viewport.dispatch('pointercancel', ptr({ target: svg, clientX: b.x, clientY: b.y }));
  return viewport.dispatch('pointerup', ptr({ target: svg, clientX: b.x, clientY: b.y }));
}

test('Shift+drag shows the marquee element positioned from client coords minus the cached viewport rect (+46 top offset)', withCanvas((ctx) => {
  const { canvas, viewport, marquee } = ctx;
  viewport.rect = { left: 30, top: 20, width: 1200, height: 800 };
  canvas.setModel(freshModel(), true);
  const svg = viewport.children[0];

  viewport.dispatch('pointerdown', ptr({ target: svg, shiftKey: true, clientX: 200, clientY: 150 }));
  viewport.dispatch('pointermove', ptr({ target: svg, shiftKey: true, clientX: 202, clientY: 151 }));
  assert.notEqual(marquee.style.display, 'block', 'under 4px: not started');
  viewport.dispatch('pointermove', ptr({ target: svg, shiftKey: true, clientX: 100, clientY: 260 }));
  assert.equal(marquee.style.display, 'block');
  assert.equal(marquee.style.left, `${100 - 30}px`);
  assert.equal(marquee.style.top, `${150 - 20 + 46}px`);
  assert.equal(marquee.style.width, '100px');
  assert.equal(marquee.style.height, '110px');
  assert.ok(viewport.classList.contains('marqueeing'));
  assert.ok(!viewport.classList.contains('panning'));

  viewport.dispatch('pointerup', ptr({ target: svg, clientX: 100, clientY: 260 }));
  assert.equal(marquee.style.display, 'none');
  assert.ok(!viewport.classList.contains('marqueeing'));
}));

test('marquee pointerup selects exactly the intersecting nodes, skips depth-0, and drops ancestors when a descendant is hit', withCanvas((ctx) => {
  const { canvas, lastSel } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  setZoom(ctx, 1.0); // t1 = 1, t2 = 0 (depth>=4 gated, depth 2/3 allowed)
  const ctrl = model.nodes.get('alpha.ctrl'), exec = model.nodes.get('alpha.exec');

  // Rect strictly inside alpha.exec (depth 3): hits alpha, alpha.ctrl, alpha.exec (+ no depth-4 leaves since t2=0)
  // Ancestors alpha/alpha.ctrl are dropped because alpha.exec (a descendant) is also hit.
  const a = toClient(ctx, exec.x + 5, exec.y + 5), b = toClient(ctx, exec.x + 20, exec.y + 20);
  // Ensure the points are inside the 1200x800 viewport for realism.
  assert.ok(a.x >= -10000);
  marqueeDrag(ctx, a, b);
  assert.deepEqual([...lastSel()], ['alpha.exec'], 'only the deepest allowed hit; root and ancestors excluded');

  // A rect covering only alpha.ctrl's header strip (outside its children) selects ctrl, not alpha.
  const c = toClient(ctx, ctrl.x + 4, ctrl.y + 2), d = toClient(ctx, ctrl.x + 30, ctrl.y + 10);
  marqueeDrag(ctx, c, d);
  assert.deepEqual([...lastSel()], ['alpha.ctrl']);
}));

test('marquee hit set is exactly the world-rect intersection across multiple siblings', withCanvas((ctx) => {
  const { canvas, lastSel } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  setZoom(ctx, 1.0);
  const exec = model.nodes.get('alpha.exec'), mgr = model.nodes.get('alpha.mgr');
  // Spans from inside exec to inside mgr (same row, y inside both).
  const y = exec.y + 10;
  const a = toClient(ctx, exec.x + 10, y), b = toClient(ctx, mgr.x + 10, y + 5);
  marqueeDrag(ctx, a, b);
  assert.deepEqual([...lastSel()].sort(), ['alpha.exec', 'alpha.mgr']);
  // Reversed drag direction yields the same set.
  marqueeDrag(ctx, b, a);
  assert.deepEqual([...lastSel()].sort(), ['alpha.exec', 'alpha.mgr']);
}));

test('marquee LOD gating: zoomed out (t1<=0.05) only depth-1 and externals/substrates are pickable; depth>=4 needs t2>0.05', withCanvas((ctx) => {
  const { canvas, lastSel } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);

  // Zoomed out: drag over the whole of alpha's body incl. nested children + ext.cli.
  setZoom(ctx, 0.3);
  const alpha = model.nodes.get('alpha'), ext = model.nodes.get('ext.cli');
  const a = toClient(ctx, ext.x - 5, alpha.y - 5), b = toClient(ctx, alpha.x + alpha.w + 5, alpha.y + alpha.h + 5);
  marqueeDrag(ctx, a, b);
  const ids = [...lastSel()].sort();
  assert.ok(ids.includes('alpha'));
  assert.ok(ids.includes('ext.cli'), 'externals stay pickable while zoomed out');
  assert.ok(ids.every(id => model.nodes.get(id).depth <= 1 || ['external', 'substrate'].includes(model.nodes.get(id).kind)),
    `no depth>=2 nodes while t1<=0.05: ${ids}`);

  // z=1: depth 2-3 allowed but depth>=4 leaves not (t2 = 0). Rect inside a leaf selects its depth-3 parent.
  setZoom(ctx, 1.0);
  const leaf = model.nodes.get('alpha.wd');
  const p = toClient(ctx, leaf.x + 5, leaf.y + 5), q = toClient(ctx, leaf.x + 10, leaf.y + 10);
  marqueeDrag(ctx, p, q);
  assert.deepEqual([...lastSel()], ['alpha.exec'], 'depth-4 leaf skipped when t2<=0.05');

  // z=2.25 (t2 = 1): the leaf itself becomes pickable (and wins as deepest descendant).
  setZoom(ctx, 2.25);
  const p2 = toClient(ctx, leaf.x + 5, leaf.y + 5), q2 = toClient(ctx, leaf.x + 10, leaf.y + 10);
  marqueeDrag(ctx, p2, q2);
  assert.deepEqual([...lastSel()], ['alpha.wd']);
}));

test('marquee pointerup hides the marquee and suppresses exactly the next click', withCanvas((ctx) => {
  const { canvas, marquee, nodeGroup, log } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  setZoom(ctx, 1.0);
  const exec = model.nodes.get('alpha.exec');
  marqueeDrag(ctx, toClient(ctx, exec.x + 5, exec.y + 5), toClient(ctx, exec.x + 20, exec.y + 20));
  assert.equal(marquee.style.display, 'none');
  const count = log.selection.length;

  const swallowed = nodeGroup('beta').dispatch('click', {});
  assert.ok(swallowed.stopped, 'first click is swallowed by the capture listener');
  assert.equal(log.selection.length, count);
  nodeGroup('beta').dispatch('click', {});
  assert.equal(log.selection.length, count + 1, 'second click goes through');
}));

test('pointercancel during a marquee hides it and selects nothing; zero-hit marquee keeps the previous selection', withCanvas((ctx) => {
  const { canvas, marquee, lastSel, log } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  setZoom(ctx, 1.0);
  canvas.selectSingle('beta');
  const exec = model.nodes.get('alpha.exec');

  const n = log.selection.length;
  marqueeDrag(ctx, toClient(ctx, exec.x + 5, exec.y + 5), toClient(ctx, exec.x + 20, exec.y + 20), { end: 'cancel' });
  assert.equal(marquee.style.display, 'none');
  assert.equal(log.selection.length, n, 'no selection change on cancel');
  assert.deepEqual([...lastSel()], ['beta']);

  // Empty region (far outside the world): nothing intersects, previous selection retained.
  const m = log.selection.length;
  marqueeDrag(ctx, toClient(ctx, -900, -900), toClient(ctx, -800, -800));
  assert.equal(log.selection.length, m, 'no notification for an empty pick');
  assert.deepEqual([...lastSel()], ['beta']);
}));

// ---------------------------------------------------------------------------
// (6) Minimap
// ---------------------------------------------------------------------------

test('minimap viewport rect tracks the camera after every apply; depth>1 nodes have no minimap rect', withCanvas((ctx) => {
  const { canvas, viewport, minimapSvg, env } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const rect = () => minimapSvg.children.at(-1);
  const check = () => {
    const c = canvas.getCamera();
    assert.equal(rect().getAttribute('x'), (-c.x / c.z).toFixed(1));
    assert.equal(rect().getAttribute('y'), (-c.y / c.z).toFixed(1));
    assert.equal(rect().getAttribute('width'), (1200 / c.z).toFixed(1));
    assert.equal(rect().getAttribute('height'), (800 / c.z).toFixed(1));
  };
  check(); // after setModel's fit
  viewport.dispatch('wheel', { clientX: 400, clientY: 300, deltaY: -80 });
  env.flushRaf();
  check();
  viewport.dispatch('wheel', { clientX: 50, clientY: 700, deltaY: 100 });
  env.flushRaf();
  check();
  panTo(ctx, -123, -45);
  check();

  // Minimap contains one rect per depth<=1 node plus the viewport rect.
  const depthLe1 = [...model.nodes.values()].filter(n => n.depth <= 1).length;
  assert.equal(minimapSvg.children.length, depthLe1 + 1);
  assert.equal(minimapSvg.getAttribute('viewBox'), `0 0 ${model.worldW} ${model.worldH}`);
}));

const marksOf = svg => svg.children.filter(c => c.classList.contains('obs-minimap-mark'));
const boxOf = el => ['x', 'y', 'width', 'height'].map(a => Number(el.getAttribute(a)));
const boxesOf = (model, ids) => ids.map(id => { const n = model.nodes.get(id); return [n.x, n.y, n.w, n.h]; });
const deepIds = (model, count) => {
  const ids = [...model.nodes.values()].filter(n => n.depth >= 2).sort((a, b) => b.depth - a.depth).slice(0, count).map(n => n.id);
  assert.equal(ids.length, count);
  return ids;
};

test('the small map marks one selected deep card and several, under the view, until the selection is cleared', withCanvas(({ canvas, minimapSvg }) => {
  const model = freshModel();
  canvas.setModel(model, true);
  const plain = [...minimapSvg.children];
  const view = plain.at(-1);
  assert.deepEqual(marksOf(minimapSvg), []);

  const ids = deepIds(model, 3);
  canvas.selectSingle(ids[0]);
  assert.deepEqual(marksOf(minimapSvg).map(boxOf), boxesOf(model, ids.slice(0, 1)));
  const [mark] = marksOf(minimapSvg);
  assert.deepEqual(['fill', 'stroke', 'stroke-width', 'vector-effect', 'pointer-events'].map(a => mark.getAttribute(a)),
    ['var(--cyan)', 'var(--cyan)', '5', 'non-scaling-stroke', 'none']);
  assert.equal(minimapSvg.children.at(-1), view, 'the view rectangle stays on top');

  canvas.toggleMulti(ids[1]);
  canvas.toggleMulti(ids[2]);
  assert.deepEqual(marksOf(minimapSvg).map(boxOf), boxesOf(model, ids));
  canvas.toggleMulti(ids[0]);
  assert.deepEqual(marksOf(minimapSvg).map(boxOf), boxesOf(model, ids.slice(1)));

  canvas.clearSelection();
  assert.deepEqual(minimapSvg.children, plain);

  canvas.selectSingle(ids[0]);
  canvas.clear();
  assert.deepEqual(minimapSvg.children, []);
}));

test('the mark on the small map follows a card drag, Reset Layout and updates', withCanvas((ctx) => {
  const { canvas, viewport, minimapSvg, nodeGroup, rootEl, env } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const [id] = deepIds(model, 1);
  const at = () => marksOf(minimapSvg).map(boxOf);
  canvas.selectSingle(id);
  const home = boxesOf(model, [id]);
  assert.deepEqual(at(), home);

  viewport.dispatch('pointerdown', ptr({ target: nodeGroup(id), clientX: 100, clientY: 100 }));
  viewport.dispatch('pointermove', ptr({ target: nodeGroup(id), clientX: 140, clientY: 130, buttons: 1 }));
  env.flushRaf();
  const dragged = boxesOf(model, [id]);
  assert.notDeepEqual(dragged, home);
  assert.deepEqual(at(), dragged);
  viewport.dispatch('pointerup', ptr({ target: nodeGroup(id), clientX: 140, clientY: 130 }));

  const next = freshModel();
  next.nodes.get(id).status = model.nodes.get(id).status === 'error' ? 'healthy' : 'error';
  canvas.setModel(next, false); // drawn again, with the card where it was dragged to
  assert.deepEqual(at(), dragged);

  findAll(rootEl, n => n.textContent === 'Reset Layout' && n.tagName === 'button')[0].click();
  assert.deepEqual(at(), home);

  const without = createDemoSnapshot();
  const drop = node => { node.children = (node.children || []).filter(c => c.id !== id); node.children.forEach(drop); };
  drop(without.root);
  const gone = normalizeSnapshot(without);
  assert.ok(!gone.nodes.has(id));
  canvas.setModel(gone, false);
  assert.deepEqual(at(), []);
}));

test('pointerdown on the minimap centers the camera on the clicked world point at the current zoom', withCanvas((ctx) => {
  const { canvas, minimapCard, env, minimapSvg } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  minimapCard.rect = { left: 900, top: 600, width: 300, height: 100 };
  const z0 = canvas.getCamera().z;

  minimapCard.dispatch('pointerdown', ptr({ clientX: 900 + 75, clientY: 600 + 25 }));
  assert.equal(env.raf.pending.size, 1, 'camera frame scheduled');
  env.flushRaf();
  // The map is drawn `meet`: one scale, centred, so this card has a margin on two sides.
  const s = Math.min(300 / model.worldW, 100 / model.worldH);
  const wx = (75 - (300 - model.worldW * s) / 2) / s, wy = (25 - (100 - model.worldH * s) / 2) / s;
  const c = canvas.getCamera();
  assert.equal(c.z, z0, 'zoom unchanged');
  near(c.x, 1200 / 2 - wx * c.z);
  near(c.y, 800 / 2 - wy * c.z);
  // The minimap rect follows after the frame.
  const rect = minimapSvg.children.at(-1);
  assert.equal(rect.getAttribute('x'), (-c.x / c.z).toFixed(1));

  // Inert after clear().
  canvas.clear();
  const before = canvas.getCamera();
  minimapCard.dispatch('pointerdown', ptr({ clientX: 950, clientY: 650 }));
  assert.deepEqual(canvas.getCamera(), before);
}));

/** Where the small map draws the middle of a node, as a pointer position: the svg's viewBox,
 *  `xMidYMid meet`, in the card. */
function onMap(ctx, node) {
  const [, , w, h] = ctx.minimapSvg.getAttribute('viewBox').split(' ').map(Number);
  const card = ctx.minimapCard, r = card.rect, edge = card.clientLeft || 0; // the border is not drawn on
  const width = r.width - 2 * edge, height = r.height - 2 * edge, s = Math.min(width / w, height / h);
  return {
    clientX: r.left + edge + (width - w * s) / 2 + (node.x + node.w / 2) * s,
    clientY: r.top + edge + (height - h * s) / 2 + (node.y + node.h / 2) * s,
  };
}

function assertCentered(canvas, node) {
  const c = canvas.getCamera();
  near(c.x + (node.x + node.w / 2) * c.z, 1200 / 2, 1e-6);
  near(c.y + (node.y + node.h / 2) * c.z, 800 / 2, 1e-6);
}

for (const [shape, size] of [['wider', { width: 600, height: 60 }], ['taller', { width: 120, height: 600 }]]) {
  test(`minimap, card ${shape} than the world: a click on a drawn node centres it, and a drag follows`, withCanvas((ctx) => {
    const { canvas, minimapCard, env } = ctx;
    const model = freshModel();
    canvas.setModel(model, true);
    minimapCard.rect = { left: 40, top: 500, ...size };
    Object.assign(minimapCard, { clientLeft: 1, clientTop: 1, clientWidth: size.width - 2, clientHeight: size.height - 2 });
    const ratio = size.width / size.height / (model.worldW / model.worldH);
    assert.ok(shape === 'wider' ? ratio > 1.2 : ratio < 0.8, 'the shapes differ');
    const [a, b, c] = ['alpha', 'beta', 'alpha.ctrl'].map(id => model.nodes.get(id));

    minimapCard.dispatch('pointerdown', ptr(onMap(ctx, a)));
    env.flushRaf();
    assertCentered(canvas, a);
    assert.ok(minimapCard.hasPointerCapture(1), 'the drag keeps the pointer');

    minimapCard.dispatch('pointermove', ptr({ pointerId: 2, ...onMap(ctx, c) }));
    env.flushRaf();
    assertCentered(canvas, a); // another pointer does not steer
    for (const node of [b, c]) {
      minimapCard.dispatch('pointermove', ptr(onMap(ctx, node)));
      env.flushRaf();
      assertCentered(canvas, node);
    }

    minimapCard.dispatch('pointerup', ptr(onMap(ctx, c)));
    assert.ok(!minimapCard.hasPointerCapture(1));
    minimapCard.dispatch('pointermove', ptr(onMap(ctx, b)));
    env.flushRaf();
    assertCentered(canvas, c);
  }));
}

test('minimap drag ends on pointercancel; other buttons and the resize edge leave the camera alone', withCanvas((ctx) => {
  const { canvas, minimapCard, env } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  minimapCard.rect = { left: 0, top: 0, width: 300, height: 100 };
  const a = model.nodes.get('alpha'), b = model.nodes.get('beta');
  const start = canvas.getCamera();

  minimapCard.dispatch('pointerdown', ptr({ button: 2, ...onMap(ctx, a) }));
  const edge = minimapCard.children[1]; // the resize edge
  edge.focus = () => {};
  edge.dispatch('pointerdown', ptr(onMap(ctx, a)));
  minimapCard.dispatch('pointermove', ptr(onMap(ctx, b)));
  env.flushRaf();
  assert.deepEqual(canvas.getCamera(), start);
  assert.ok(!minimapCard.hasPointerCapture(1));

  minimapCard.dispatch('pointerdown', ptr(onMap(ctx, a)));
  minimapCard.dispatch('pointercancel', ptr(onMap(ctx, a)));
  minimapCard.dispatch('pointermove', ptr(onMap(ctx, b)));
  env.flushRaf();
  assertCentered(canvas, a);
}));

test('minimap click stops a running zoom animation', withCanvas((ctx) => {
  const { canvas, minimapCard, env } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  minimapCard.rect = { left: 0, top: 0, width: 300, height: 100 };
  const a = model.nodes.get('alpha');

  canvas.zoomToNode('beta');
  assert.equal(env.raf.pending.size, 1, 'animation pending');
  minimapCard.dispatch('pointerdown', ptr(onMap(ctx, a)));
  env.advance(1000);
  env.flushRaf(1000);
  env.flushRaf(1000);
  assertCentered(canvas, a);
}));

// ---------------------------------------------------------------------------
// (7) zoomToNode / focusAndSelect / dblclick / keyboard
// ---------------------------------------------------------------------------

test('focusAndSelect selects exactly that node, notifies once, and starts an animated fit that reserves the 420px panel', withCanvas((ctx) => {
  const { canvas, env, log, lastSel } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  canvas.selectSingle('beta');
  const n = log.selection.length;

  canvas.focusAndSelect('alpha.ctrl');
  assert.equal(log.selection.length, n + 1, 'exactly one onSelectionChange');
  assert.deepEqual([...lastSel()], ['alpha.ctrl']);
  assert.equal(env.raf.pending.size, 1, 'animation pending');

  env.advance(1000);
  env.flushRaf(1000);
  assert.equal(env.raf.pending.size, 0);
  const node = model.nodes.get('alpha.ctrl'), c = canvas.getCamera();
  // Selection non-empty => reservePanel: available width shrinks by 420, pad 48.
  const z = Math.min(Math.max(200, 1200 - 420 - 96) / node.w, Math.max(160, 800 - 96) / node.h);
  const zc = Math.max(0.14, Math.min(4.5, z));
  near(c.z, zc);
  near(c.x, (1200 - 420 - node.w * zc) / 2 - node.x * zc);
  near(c.y, (800 - node.h * zc) / 2 - node.y * zc);
  // Node's right edge is left of the 420px panel.
  assert.ok(c.x + (node.x + node.w) * c.z <= 1200 - 420 + 1e-6);
}));

test('dblclick on a node box selects it and animates to fit with 48px padding', withCanvas((ctx) => {
  const { canvas, env, nodeGroup, lastSel } = ctx;
  const model = freshModel();
  canvas.setModel(model, true);
  const ev = nodeGroup('alpha.mgr').dispatch('dblclick', {});
  assert.ok(ev.stopped, 'does not bubble to the viewport');
  assert.deepEqual([...lastSel()], ['alpha.mgr']);
  assert.equal(env.raf.pending.size, 1);
  env.advance(1000);
  env.flushRaf(1000);
  const node = model.nodes.get('alpha.mgr'), c = canvas.getCamera();
  const availW = Math.max(200, 1200 - 420 - 96), availH = Math.max(160, 800 - 96);
  near(c.z, Math.min(4.5, Math.max(0.14, Math.min(availW / node.w, availH / node.h))));
}));

test('Enter and Space on a node box select it; Shift/Meta/Ctrl+Enter toggle multi-select; other keys and child targets are ignored', withCanvas((ctx) => {
  const { canvas, nodeGroup, lastSel, log } = ctx;
  canvas.setModel(freshModel(), true);
  const box = nodeGroup('alpha');

  let ev = box.dispatch('keydown', { key: 'Enter' });
  assert.equal(ev.defaultPrevented, true);
  assert.deepEqual([...lastSel()], ['alpha']);

  ev = nodeGroup('beta').dispatch('keydown', { key: ' ' });
  assert.equal(ev.defaultPrevented, true);
  assert.deepEqual([...lastSel()], ['beta']);

  for (const mod of ['shiftKey', 'metaKey', 'ctrlKey']) {
    canvas.clearSelection();
    nodeGroup('alpha').dispatch('keydown', { key: 'Enter' });
    ev = nodeGroup('beta').dispatch('keydown', { key: 'Enter', [mod]: true });
    assert.equal(ev.defaultPrevented, true);
    assert.deepEqual([...lastSel()].sort(), ['alpha', 'beta'], `${mod}+Enter adds to the selection`);
  }

  const n = log.selection.length;
  ev = box.dispatch('keydown', { key: 'a' });
  assert.equal(ev.defaultPrevented, false);
  ev = box.dispatch('keydown', { key: 'Escape' });
  assert.equal(ev.defaultPrevented, false);
  // Events whose target is a child element of the box (e.g. the frame rect) are ignored by that box's handler.
  const child = box.children[0];
  ev = child.dispatch('keydown', { key: 'Enter' });
  assert.equal(ev.defaultPrevented, false);
  assert.equal(log.selection.length, n, 'no selection change for ignored keys');
}));

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------

const wider = () => {
  const s = createDemoSnapshot();
  s.root.children.push(...Array.from({ length: 6 }, (_, i) => ({ id: `new.${i}`, label: `New ${i}`, kind: 'coglet' })));
  return normalizeSnapshot(s);
};

test('an overview refits a picture that grew until the person moves the camera, and always shows insides', withCanvas((ctx) => {
  const { canvas, viewport, nodeGroup } = ctx;
  canvas.setModel(freshModel(), true);
  const first = canvas.getCamera();
  const container = [...freshModel().nodes.values()].find(n => n.depth === 1 && n.kind !== 'external' && freshModel().childrenMap.get(n.id)?.length);
  canvas.setModel(wider(), false);
  const grown = canvas.getCamera();
  assert.notDeepEqual(grown, first, 'refitted');
  canvas.fitWholePicture();
  assert.deepEqual(canvas.getCamera(), grown, 'to the whole picture');
  viewport.rect = { left: 0, top: 0, width: 600, height: 800 };
  ctx.env.resize();
  assert.ok(canvas.getCamera().z < grown.z, 'and to a smaller window');
  setZoom(ctx, 0.2);
  assert.equal(+lodPair(nodeGroup, container.id).second.getAttribute('opacity'), 1);
  viewport.dispatch('wheel', { clientX: 5, clientY: 5, deltaY: -50 });
  const moved = canvas.getCamera();
  canvas.setModel(freshModel(), false);
  assert.deepEqual(canvas.getCamera(), moved, 'a camera the person moved stays');
}, { overview: true }));

for (const [what, move] of [['zoom', canvas => canvas.zoomBy(1.25)], ['pan', canvas => canvas.panBy(80, 0)]]) {
  test(`an overview no longer refits after a ${what} by key`, withCanvas(({ canvas, env }) => {
    canvas.setModel(freshModel(), true);
    assert.equal(move(canvas), true);
    env.flushRaf();
    const moved = canvas.getCamera();
    canvas.setModel(wider(), false);
    env.resize();
    assert.deepEqual(canvas.getCamera(), moved);
  }, { overview: true }));
}

test('a camera key ends a running fit animation', withCanvas(({ canvas, env }) => {
  canvas.setModel(freshModel(), true);
  canvas.zoomBy(2);
  canvas.fitWholePicture(true);
  canvas.panBy(80, 0);
  const moved = canvas.getCamera();
  env.advance(1000);
  env.flushRaf();
  assert.deepEqual(canvas.getCamera(), moved);
}));

test('an overview that grows during a Shift-drag refits on release, not under the rectangle', withCanvas(({ canvas, viewport }) => {
  canvas.setModel(freshModel(), true);
  const svg = viewport.children[0];
  const first = canvas.getCamera();
  viewport.dispatch('pointerdown', ptr({ target: svg, shiftKey: true, clientX: 0, clientY: 0 }));
  viewport.dispatch('pointermove', ptr({ target: svg, clientX: 50, clientY: 50 }));
  canvas.setModel(wider(), false);
  assert.deepEqual(canvas.getCamera(), first);
  viewport.dispatch('pointerup', ptr({ target: svg, clientX: 50, clientY: 50 }));
  const after = canvas.getCamera();
  assert.notDeepEqual(after, first);
  canvas.fitWholePicture();
  assert.deepEqual(canvas.getCamera(), after);
}, { overview: true }));

test('a press that an overview refits under pans from the new camera', withCanvas(({ canvas, viewport, env }) => {
  canvas.setModel(freshModel(), true);
  const svg = viewport.children[0];
  viewport.dispatch('pointerdown', ptr({ target: svg, clientX: 0, clientY: 0 }));
  canvas.setModel(wider(), false);
  const fitted = canvas.getCamera();
  viewport.dispatch('pointermove', ptr({ target: svg, clientX: 30, clientY: 20 }));
  env.flushRaf();
  viewport.dispatch('pointerup', ptr({ target: svg, clientX: 30, clientY: 20 }));
  assert.equal(canvas.getCamera().x, fitted.x + 30);
  assert.equal(canvas.getCamera().y, fitted.y + 20);
}, { overview: true }));

test('without overview an update never moves the camera', withCanvas(({ canvas }) => {
  canvas.setModel(freshModel(), true);
  const c = canvas.getCamera();
  canvas.setModel(wider(), false);
  assert.deepEqual(canvas.getCamera(), c);
}));
