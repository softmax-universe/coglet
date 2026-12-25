import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { consoleToSnapshot } from '../console-adapter.mjs';
import { createDemoSnapshot, demoCogletViews } from '../demo-fixture.mjs';

// Console Release Gate (node leg): drives the *live* pipeline end to end under a
// minimal DOM stub (no browser):
//   router console.json -> consoleToSnapshot -> createObservabilityUI -> canvas / table / panel
// for a multi-device Cogent with a hub, two devices, a connected + a faulted + a paused +
// a health-less coglet. Covers metrics, anomalies, the table, location container + drag,
// Patches / Memories, Send Event, Join Session, scope fencing and the dark/light token
// contract. The real-Chromium counterpart is test_live_gate.py (needs Playwright + Chromium, so
// it is run locally / in the browser workflow, not in the required node leg). Test-only: no
// production behavior change; where current behavior is surprising it is pinned with a comment.
//
// "Multi-device" here means one router hub observing coglets bound to several devices, which is
// what the live export models; the adapter's output has no wires (edges: []) and no inbound
// event contract, which several cases below pin explicitly.

class StubEvent {
  constructor(type, init = {}) {
    this.type = type;
    this.defaultPrevented = false;
    this.target = null;
    this.button = 0;
    this.pointerId = 1;
    Object.assign(this, init);
  }
  preventDefault() { this.defaultPrevented = true; }
  stopPropagation() { this.stopped = true; }
}

class StubClassList {
  constructor(owner) { this.owner = owner; }
  _set() { return new Set(this.owner.className.split(/\s+/).filter(Boolean)); }
  _write(set) { this.owner.className = [...set].join(' '); }
  add(...names) { const s = this._set(); names.forEach(n => s.add(n)); this._write(s); }
  remove(...names) { const s = this._set(); names.forEach(n => s.delete(n)); this._write(s); }
  contains(name) { return this._set().has(name); }
  toggle(name, force) {
    const s = this._set();
    const on = force === undefined ? !s.has(name) : !!force;
    if (on) s.add(name); else s.delete(name);
    this._write(s);
    return on;
  }
}

class StubNode {
  constructor() { this.parentNode = null; this.childNodes = []; }
  get firstChild() { return this.childNodes[0] ?? null; }
  get children() { return this.childNodes.filter(c => c instanceof StubElement); }
  get childElementCount() { return this.children.length; }
  append(...items) {
    for (const item of items) {
      const node = typeof item === 'string' ? new StubText(item) : item;
      node.remove?.();
      node.parentNode = this;
      this.childNodes.push(node);
    }
  }
  appendChild(node) { this.append(node); return node; }
  replaceChildren(...items) {
    for (const c of this.childNodes) c.parentNode = null;
    this.childNodes = [];
    this.append(...items);
  }
  remove() {
    if (!this.parentNode) return;
    const siblings = this.parentNode.childNodes;
    const i = siblings.indexOf(this);
    if (i >= 0) siblings.splice(i, 1);
    this.parentNode = null;
  }
}

class StubText extends StubNode {
  constructor(text) { super(); this.data = String(text); }
  get textContent() { return this.data; }
  set textContent(v) { this.data = String(v); }
}

class StubElement extends StubNode {
  constructor(tag, ns = null) {
    super();
    this.tagName = tag.toUpperCase();
    this.localName = tag;
    this.namespaceURI = ns;
    this.attrs = new Map();
    this.listeners = new Map();
    this.style = {};
    this.dataset = {};
    this.className = '';
    this.classList = new StubClassList(this);
    this.hidden = false;
    this.disabled = false;
    this.id = '';
    this.open = false;
    this.tabIndex = 0;
    this.captured = new Set();
  }
  get textContent() { return this.childNodes.map(c => c.textContent).join(''); }
  set textContent(v) { this.replaceChildren(String(v)); }
  setAttribute(k, v) {
    const s = String(v);
    this.attrs.set(k, s);
    if (k === 'class') this.className = s;
    else if (k === 'id') this.id = s;
    else if (k === 'hidden') this.hidden = true;
    else if (k === 'value') this.value = s;
    else if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-(\w)/g, (_, c) => c.toUpperCase())] = s;
  }
  removeAttribute(k) { this.attrs.delete(k); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  hasPointerCapture(id) { return this.captured.has(id); }
  setPointerCapture(id) { this.captured.add(id); }
  releasePointerCapture(id) { this.captured.delete(id); }
  getBoundingClientRect() { return { left: 0, top: 0, right: 1200, bottom: 800, width: 1200, height: 800 }; }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  removeEventListener(type, fn) {
    const list = this.listeners.get(type) || [];
    const i = list.indexOf(fn);
    if (i >= 0) list.splice(i, 1);
  }
  // Bubbling dispatch (target -> ancestors) so card clicks reach viewport/tree listeners.
  dispatchEvent(ev) {
    ev.target ??= this;
    const results = [];
    for (let n = this; n instanceof StubElement && !ev.stopped; n = n.parentNode) {
      for (const fn of [...(n.listeners.get(ev.type) || [])]) results.push(fn(ev));
    }
    ev.results = results;
    return !ev.defaultPrevented;
  }
  dispatch(type, init = {}) {
    const ev = new StubEvent(type, init);
    this.dispatchEvent(ev);
    return Promise.all(ev.results);
  }
  click() { this.dispatchEvent(new StubEvent('click')); }
  focus() {}
  showModal() { this.open = true; }
  close() { this.open = false; }
  closest(sel) {
    for (let n = this; n instanceof StubElement; n = n.parentNode) if (n._matches(sel)) return n;
    return null;
  }
  _matches(sel) {
    const attr = /^\[data-([a-z-]+)="([^"]*)"\]$/.exec(sel);
    if (attr) {
      const key = attr[1].replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      return this.dataset[key] === attr[2];
    }
    if (sel.startsWith('.')) return this.classList.contains(sel.slice(1));
    return this.localName === sel.toLowerCase();
  }
  // Supports a space-separated descendant chain (`.a .b`) of the simple selectors in _matches().
  querySelectorAll(sel) {
    const parts = sel.trim().split(/\s+/);
    let scope = [this];
    for (const part of parts) {
      const next = [];
      for (const base of scope) {
        const walk = (n) => { for (const c of n.children) { if (c._matches(part) && !next.includes(c)) next.push(c); walk(c); } };
        walk(base);
      }
      scope = next;
    }
    return scope;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}

class StubInputElement extends StubElement { constructor() { super('input'); this.value = ''; } }
class StubTextAreaElement extends StubElement {
  constructor() { super('textarea'); this.value = ''; }
  set textContent(v) { super.textContent = v; this.value = String(v); }
  get textContent() { return super.textContent; }
}

function installDom() {
  const windowListeners = new Map();
  const win = {
    addEventListener(type, fn) {
      if (!windowListeners.has(type)) windowListeners.set(type, new Set());
      windowListeners.get(type).add(fn);
    },
    removeEventListener(type, fn) { windowListeners.get(type)?.delete(fn); },
    listenerCount: (type) => windowListeners.get(type)?.size ?? 0,
    fire(type, ev) { for (const fn of [...(windowListeners.get(type) || [])]) fn(ev); },
  };
  const doc = {
    createElement(tag) {
      if (tag === 'input') return new StubInputElement();
      if (tag === 'textarea') return new StubTextAreaElement();
      return new StubElement(tag);
    },
    createElementNS: (ns, tag) => new StubElement(tag, ns),
    createTextNode: (t) => new StubText(t),
  };
  const rafQueue = [];
  const saved = {};
  const globals = {
    window: win,
    document: doc,
    HTMLInputElement: StubInputElement,
    HTMLTextAreaElement: StubTextAreaElement,
    requestAnimationFrame: (cb) => { rafQueue.push(cb); return rafQueue.length; },
    cancelAnimationFrame: () => {},
  };
  for (const [k, v] of Object.entries(globals)) {
    saved[k] = Object.getOwnPropertyDescriptor(globalThis, k);
    Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true });
  }
  return {
    win,
    container: new StubElement('div'),
    flushRaf() { const q = rafQueue.splice(0); for (const cb of q) cb(0); },
    restore() {
      for (const [k, d] of Object.entries(saved)) {
        if (d) Object.defineProperty(globalThis, k, d); else delete globalThis[k];
      }
    },
  };
}

const { createObservabilityUI } = await import('../index.mjs');
const { normalizeSnapshot } = await import('../model.mjs');

// ---- Live multi-device fixture ------------------------------------------------

const NOW = 1_800_000_000;
const HUB = 'aa'.repeat(32);
const SESSION = 'ee'.repeat(32);
const DEV_A = 'b1'.repeat(32);
const DEV_B = 'b2'.repeat(32);
const C_RUN = `coglet:${'c1'.repeat(32)}`; // running, connected, 1200 tok/m
const C_FAULT = `coglet:${'c2'.repeat(32)}`; // faulted -> degraded anomaly
const C_PAUSE = `coglet:${'c3'.repeat(32)}`; // paused, device B disconnected -> attention
const C_NOHEALTH = `coglet:${'c4'.repeat(32)}`; // no health report -> unknown, never stopped
const DEV_A_ID = `device:${DEV_A}`;
const DEV_B_ID = `device:${DEV_B}`;
const HUB_ID = `hub:${HUB}`;

function liveExport(over = {}) {
  return {
    version: 1, published_at: NOW, session: SESSION, hub: HUB,
    process: { cpu_pct: 12.5, rss_bytes: 150 * 1024 * 1024 },
    presence: null,
    targets: [
      { coglet: C_RUN, device: DEV_A, connected: true, status: { state: 'running', step: '7', pending: 0 },
        events: [{ source: `surface:${'dd'.repeat(32)}`, target: C_RUN, seq: '3', kind: 'sensor.tick' }],
        usage: { tokens_per_min: 1200 } },
      { coglet: C_FAULT, device: DEV_A, connected: true, status: { state: 'faulted', step: '9', pending: 4 },
        events: [], usage: { tokens_per_min: 300 } },
      { coglet: C_PAUSE, device: DEV_B, connected: false, status: { state: 'paused' },
        events: [], usage: { tokens_per_min: null } },
      { coglet: C_NOHEALTH, device: DEV_B, connected: false, status: null, events: [], usage: { tokens_per_min: 0 } },
    ],
    ...over,
  };
}
const liveSnapshot = (over) => consoleToSnapshot(liveExport(over), { nowSec: NOW });

function mount(options) {
  const env = installDom();
  const ui = createObservabilityUI(env.container, options);
  const rootEl = env.container.children[0];
  const sel = (s) => rootEl.querySelector(s);
  const node = (id) => rootEl.querySelector(`[data-node-id="${id}"]`);
  const panel = () => rootEl.querySelector('.obs-panel');
  const text = (s) => sel(s)?.textContent ?? '';
  const tick = () => new Promise(r => setImmediate(r));
  return { ...env, ui, rootEl, sel, node, panel, text, tick };
}
function withUi(fn, options) {
  const env = mount(options);
  const done = () => { env.ui.destroy(); env.restore(); };
  let out;
  try { out = fn(env); } catch (e) { done(); throw e; }
  if (out && typeof out.then === 'function') return out.finally(done);
  done();
  return out;
}

// ---- 1. Live topology: hub -> devices -> coglets --------------------------------

test('live export renders a multi-device Cogent: hub root, one node per device, one card per coglet', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  const model = normalizeSnapshot(liveSnapshot());
  assert.equal(model.nodes.size, 1 + 2 + 4);
  assert.deepEqual(model.childrenMap.get(HUB_ID), [DEV_A_ID, DEV_B_ID]);
  assert.deepEqual(model.childrenMap.get(DEV_A_ID), [C_RUN, C_FAULT]);
  assert.deepEqual(model.childrenMap.get(DEV_B_ID), [C_PAUSE, C_NOHEALTH]);
  for (const id of model.nodes.keys()) assert.ok(env.node(id), `canvas card for ${id}`);
  assert.equal(env.text('strong'), `HUB ${HUB.slice(0, 8)}`.toUpperCase());
  assert.match(env.text('.obs-statusbar'), /7 nodes · 0 wires/);
  // The table shows them as a tree. The list has a row for each coglet, and for the device that is not connected.
  env.sel('.obs-view-toggle').click();
  assert.equal(env.rootEl.querySelectorAll('.tp-name').length, 7);
  env.rootEl.querySelectorAll('.tp-shape button').find(b => b.textContent === 'List').click();
  assert.equal(env.rootEl.querySelectorAll('.tp-name').length, 5);
  env.sel('.obs-view-toggle').click();
}));

// ---- 2. Metrics: rolled-up numerics, honest unknowns ---------------------------------

test('hub metrics roll up tok/m, CPU and RSS; unknown coglet numerics stay explicit (never 0)', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  env.node(HUB_ID).click();
  assert.equal(env.panel().hidden, false);
  const cards = env.panel().querySelectorAll('.metric-card');
  assert.deepEqual(cards.map(c => c.children[0].children[0].textContent), ['Tokens/m', 'CPU', 'RSS']);
  assert.deepEqual(cards.map(c => c.children[1].textContent), ['1.5k tok/m', '12.5%', '150.0 MiB']);
  // Single honest sample: peak equals latest, no invented history.
  assert.equal(cards[1].children[0].children[1].textContent, 'pk 12.5');

  // Paused coglet reported tokens_per_min: null -> em dash, not 0.
  env.node(C_PAUSE).click();
  const pausedCards = env.panel().querySelectorAll('.metric-card');
  assert.equal(pausedCards.length, 1);
  assert.equal(pausedCards[0].children[1].textContent, '\u2014');
  assert.equal(pausedCards[0].children[0].children[1].textContent, 'pk \u2014');

  // An honest idle zero is shown as 0, distinct from unknown.
  env.node(C_NOHEALTH).click();
  assert.equal(env.panel().querySelector('.metric-card').children[1].textContent, '0 tok/m');
}));

test('metric card opens the Graph view with a single live sample; every range shows the same sample', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  env.node(C_RUN).click();
  env.panel().querySelector('.metric-card').click();
  assert.ok(env.panel().querySelector('.graph-panel'));
  assert.equal(env.panel().querySelector('.graph-readout').children[1].textContent, '1.2k tok/m');
  for (const r of ['5m', '1h', '6h', '24h']) {
    env.panel().querySelectorAll('button').find(b => b.dataset.range === r).click();
    assert.equal(env.panel().querySelector('.graph-readout').children[1].textContent, '1.2k tok/m', r);
  }
}));

// ---- 3. Anomalies: lifecycle -> card status ----------------------------------------------

test('anomalies: faulted -> degraded, paused -> attention (dashed amber), health-less -> unknown, disconnect marks device unknown', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  const model = normalizeSnapshot(liveSnapshot());
  assert.equal(model.nodes.get(C_RUN).status, 'healthy');
  assert.equal(model.nodes.get(C_FAULT).status, 'degraded');
  assert.equal(model.nodes.get(C_PAUSE).status, 'attention');
  assert.equal(model.nodes.get(C_NOHEALTH).status, 'unknown');
  assert.equal(model.nodes.get(DEV_A_ID).status, 'healthy');
  assert.equal(model.nodes.get(DEV_B_ID).status, 'unknown', 'a disconnected device is unknown, not stopped');
  assert.match(model.nodes.get(C_PAUSE).subtitle, /^disconnected · /);
  assert.match(model.nodes.get(C_FAULT).description, /^step 9 · pending 4$/);
  assert.equal(model.nodes.get(C_NOHEALTH).description, 'No fresh health report');

  // The paused coglet's card frame carries the attention dash; healthy/degraded ones do not.
  const frame = (id) => env.node(id).children.find(c => c.getAttribute('class') === 'frame');
  assert.equal(frame(C_PAUSE).getAttribute('stroke-dasharray'), '6 4');
  assert.equal(frame(C_PAUSE).getAttribute('stroke'), 'var(--card-stroke-attn)');
  assert.equal(frame(C_RUN).getAttribute('stroke-dasharray'), null);
  assert.equal(frame(C_FAULT).getAttribute('stroke-dasharray'), null);
}));

test('faulted, stopped and unknown cards are pairwise distinguishable, and stopped is not by colour alone', () => withUi((env) => {
  const { targets } = liveExport();
  env.ui.update(liveSnapshot({
    targets: targets.map(t => (t.coglet === C_PAUSE ? { ...t, status: { state: 'stopped' } } : t)),
  }));
  const look = (id) => {
    const [frame, dot] = ['rect', 'circle'].map(tag => env.node(id).children.find(c => c.localName === tag));
    return { fill: dot.getAttribute('fill'), ring: dot.getAttribute('stroke'), frame: frame.getAttribute('stroke') };
  };
  const faulted = look(C_FAULT), stopped = look(C_PAUSE), unknown = look(C_NOHEALTH);
  assert.deepEqual(faulted, { fill: 'var(--exc-red)', ring: null, frame: 'var(--card-stroke-err)' });
  assert.deepEqual(stopped, { fill: 'none', ring: 'var(--muted)', frame: 'var(--card-stroke)' });
  assert.deepEqual(unknown, { fill: 'var(--muted)', ring: null, frame: 'var(--card-stroke)' });
  assert.equal(new Set([faulted, stopped, unknown].map(v => JSON.stringify(v))).size, 3);
}));

test('degraded, stopped and unknown are stated as text in the inspector and canvas name', () => withUi((env) => {
  const { targets } = liveExport();
  const stopped = liveSnapshot({
    targets: targets.map(t => (t.coglet === C_PAUSE ? { ...t, status: { state: 'stopped' } } : t)),
  });
  env.ui.update(stopped);
  for (const [id, status] of [[C_FAULT, 'degraded'], [C_PAUSE, 'stopped'], [C_NOHEALTH, 'unknown']]) {
    env.node(id).click();
    assert.equal(env.text('.sp-status'), `Status: ${status}`);
    assert.equal(env.sel('.sp-status').hidden, false);
    assert.ok(env.text('.sp-sub'), 'description is kept');
    assert.doesNotMatch(env.text('.sp-sub'), /Status:/);
    assert.ok(env.node(id).getAttribute('aria-label').endsWith(`, status ${status}`));
  }
  // Multi-select has no single status to state.
  env.node(C_FAULT).dispatch('click', { shiftKey: true });
  assert.equal(env.sel('.sp-status').hidden, true);
  assert.equal(env.text('.sp-status'), '');
}));

test('observed deliveries surface as payload-free signal events in the Events list', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  env.node(C_RUN).click();
  // The router exports delivery observations without timestamps (ageMin is pinned to 0), so they sit
  // inside every time range; summaries carry only the sequence, never a payload.
  const rows = env.panel().querySelectorAll('.event-row');
  assert.equal(rows.length, 1);
  assert.equal(rows[0].querySelector('.ev-type').textContent, 'sensor.tick');
  assert.equal(rows[0].querySelector('.ev-summary').textContent, 'Observed delivery #3');
  assert.equal(rows[0].querySelector('.ev-payload'), null, 'payloads are never exported');
  assert.equal(rows[0].querySelector('.ev-badge').textContent, 'signal');
  assert.match(env.panel().textContent, /Events \(1\)/);

  // A coglet with no observations shows the explicit empty state, not fabricated rows.
  env.node(C_FAULT).click();
  assert.equal(env.panel().querySelectorAll('.event-row').length, 0);
  assert.match(env.panel().textContent, /No events reported\./);
}));

// ---- 4. Table / selection / multi-select --------------------------------------------------

test('selecting a coglet in the table opens its panel; shift-click multi-selects', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  env.sel('.obs-view-toggle').click();
  assert.equal(env.sel('.obs-table').hidden, false);

  const row = (id) => env.rootEl.querySelectorAll('.tp-row').find(r => r.dataset.nodeId === id);
  row(C_FAULT).click();
  assert.equal(env.panel().hidden, false);
  assert.equal(env.text('.sp-address'), `Hub${HUB.slice(0, 8)}.Device${DEV_A.slice(0, 8)}.Coglet${'c2'.repeat(4)}`);
  row(C_FAULT).click(); // re-click closes
  assert.equal(env.panel().hidden, true);

  row(C_RUN).click();
  row(C_PAUSE).dispatch('click', { shiftKey: true });
  assert.equal(env.text('.sp-address'), '2 selected nodes');
  // Multi-select rolls up the numeric series; the paused unknown does not poison the sum.
  assert.equal(env.panel().querySelector('.metric-card').children[1].textContent, '1.2k tok/m');
}));

// ---- 5. Location container + drag -----------------------------------------------------------

test('a runtime `location` container is retained by the model and dragging it carries its descendants', () => withUi((env) => {
  const snap = liveSnapshot();
  snap.root.children[0].kind = 'location'; // host promotes a device to a runtime location
  env.ui.update(snap);
  const model = normalizeSnapshot(snap);
  assert.equal(model.nodes.get(DEV_A_ID).kind, 'location');
  assert.equal(model.nodes.get(DEV_B_ID).kind, 'group');

  const viewport = env.sel('.obs-viewport');
  const reset = env.sel('.obs-reset-layout');
  assert.equal(reset.hidden, true);
  const tf = (id) => env.node(id).getAttribute('transform');
  const before = { dev: tf(DEV_A_ID), kid: tf(C_RUN), other: tf(DEV_B_ID) };

  viewport.dispatch('pointerdown', { target: env.node(DEV_A_ID), clientX: 100, clientY: 100 });
  viewport.dispatch('pointermove', { target: env.node(DEV_A_ID), clientX: 160, clientY: 130 });
  env.flushRaf();
  viewport.dispatch('pointerup', { target: env.node(DEV_A_ID), clientX: 160, clientY: 130 });

  assert.notEqual(tf(DEV_A_ID), before.dev, 'location card moved');
  assert.equal(tf(DEV_B_ID), before.other, 'unrelated device untouched');
  assert.equal(reset.hidden, false, 'Reset Layout offered after a move');
  assert.equal(env.panel().hidden, true, 'a drag never selects');

  // Same-scope refresh preserves the manual offset; a new producer session (scope) clears it.
  const moved = tf(DEV_A_ID);
  env.ui.update(liveSnapshot());
  assert.equal(tf(DEV_A_ID), moved, 'manual offset kept on same-scope update');
  assert.equal(reset.hidden, false);
  env.ui.update(liveSnapshot({ session: 'ff'.repeat(32) }));
  assert.equal(reset.hidden, true, 'new session clears layout offsets');
  assert.equal(tf(DEV_A_ID), before.dev);
  assert.notEqual(moved, before.dev);
}));

// ---- 6. Patches / Memories (host-supplied; absent stays explicit) -------------------------------

test('Patches/Memories: absent patch history is "not provided"; memories absent is "not enabled" until the host grants and queries', async () => {
  const queries = [];
  const env = mount({ onQueryMemories: async (address, query) => { queries.push([address, query]); return [{ id: 'm1', ts: 't', summary: 's', content: '<img src=x onerror=1>' }]; } });
  try {
    env.ui.update(liveSnapshot());
    env.node(C_RUN).click();
    const tab = (name) => env.panel().querySelectorAll('button').find(b => b.dataset.tab === name);

    tab('patches').click();
    assert.equal(env.panel().querySelector('.patches-panel .obs-empty').textContent, 'Patch history not provided by host');

    tab('memories').click();
    // The live adapter never prefills memories: absent => host has not granted access.
    assert.equal(env.panel().querySelector('.memories-panel .obs-empty').textContent, 'Memory access not enabled by host');
    assert.ok(env.panel().querySelector('.memories-panel form'), 'query form exists because the host supplied onQueryMemories');

    const form = env.panel().querySelector('.memories-panel form');
    form.querySelector('input').value = 'policy';
    await form.dispatch('submit');
    assert.deepEqual(queries, [[`Hub${HUB.slice(0, 8)}.Device${DEV_A.slice(0, 8)}.Coglet${'c1'.repeat(4)}`, 'policy']]);
    const pre = env.panel().querySelector('.memories-panel pre');
    assert.equal(pre.textContent, '<img src=x onerror=1>');
    assert.equal(env.panel().querySelector('.memories-panel').querySelectorAll('img').length, 0, 'content stays inert text');

    // Selection change resets to Overview; the memory form is not carried across selections.
    env.node(C_FAULT).click();
    assert.equal(env.panel().querySelector('.memories-panel'), null);
  } finally { env.ui.destroy(); env.restore(); }
});

// ---- 7. Send Event / Join Session: opt-in, symbolic, fail-closed -----------------------------------

test('without host hooks neither Send Event nor Join Session exists on a live node', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  env.node(C_RUN).click();
  assert.equal(env.panel().querySelector('.send-event'), null);
  assert.ok(!env.panel().querySelectorAll('button').some(b => b.textContent.startsWith('Join Session')));
}));

test('Send Event on a live coglet is disabled: the adapter declares no inbound contract and freeform is off', () => {
  const calls = [];
  return withUi((env) => {
    env.ui.update(liveSnapshot());
    env.node(C_RUN).click();
    const drawer = env.panel().querySelector('.send-event');
    assert.ok(drawer, 'drawer exists because onSendEvent is supplied');
    const form = drawer.querySelector('form');
    assert.equal(form.querySelector('select').disabled, true);
    assert.equal(form.querySelectorAll('button').find(b => b.textContent === 'Send').disabled, true);
    assert.ok(drawer.textContent.includes('No inbound event contract declared'));
    form.dispatch('submit');
    assert.deepEqual(calls, [], 'a disabled form never reaches the host');
  }, { onSendEvent: () => { calls.push('send'); } });
});

test('Send Event + Join Session dispatch symbolically when the host publishes a contract and sessions', async () => {
  const sent = [], joined = [];
  const env = mount({
    onSendEvent: async (...a) => { sent.push(a); },
    onJoinSession: async (...a) => { joined.push(a); },
  });
  try {
    const snap = liveSnapshot();
    const run = snap.root.children[0].children[0];
    run.ioContract = { requests: [{ name: 'operator.ping', from: 'External.OperatorCli', schema: '{}' }] };
    run.sessions = [{ id: 'session-a', model: 'gpt-x', state: 'running', tokPerMin: 1200, startedAt: '2026-01-01T10:00:00Z' }];
    env.ui.update(snap);
    env.node(C_RUN).click();

    const form = env.panel().querySelector('.send-event form');
    // The stub <select> has no options, so seed its value as a real DOM would after option selection.
    form.querySelector('select').value = 'operator.ping';
    form.querySelector('textarea').value = 'not json';
    await form.dispatch('submit');
    assert.equal(sent.length, 0, 'invalid JSON is refused before dispatch');
    assert.ok(env.panel().querySelector('.send-event').textContent.includes('Event payload must be valid JSON'));

    form.querySelector('select').value = 'operator.ping';
    form.querySelector('textarea').value = '{"n":1}';
    await form.dispatch('submit');
    assert.deepEqual(sent, [[`Hub${HUB.slice(0, 8)}.Device${DEV_A.slice(0, 8)}.Coglet${'c1'.repeat(4)}`, 'operator.ping', { n: 1 }]]);

    const join = env.panel().querySelectorAll('button').find(b => b.textContent === 'Join Session \u00b7 session-a');
    join.click();
    await env.tick();
    assert.deepEqual(joined, [[`Hub${HUB.slice(0, 8)}.Device${DEV_A.slice(0, 8)}.Coglet${'c1'.repeat(4)}`, 'session-a']]);
    assert.ok(env.panel().querySelector('.sp-actions').textContent.includes('Session joined'));
  } finally { env.ui.destroy(); env.restore(); }
});

// ---- 8. Fail-closed freshness / identity: the view clears instead of showing stale data as live ----

test('a stale or error export is refused by the adapter; the UI shows an alert and recovers on the next fresh export', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  assert.equal(env.sel('.obs-error-banner'), null);

  assert.throws(() => consoleToSnapshot(liveExport(), { nowSec: NOW + 9 }), /stale or invalid/);
  assert.throws(() => consoleToSnapshot(liveExport({ error: 'router metadata unavailable' }), { nowSec: NOW }), /unavailable/);
  // Host contract: on adapter failure it clears the view with update(null).
  env.ui.update(null);
  assert.equal(env.sel('.obs-error-banner').getAttribute('role'), 'alert');
  assert.equal(env.node(C_RUN), null, 'no stale cards remain');

  env.ui.update(liveSnapshot());
  assert.equal(env.sel('.obs-error-banner'), null);
  assert.ok(env.node(C_RUN));
}));

test('selection survives a same-session refresh but a new producer session resets scope, selection and panel', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  env.node(C_FAULT).click();
  assert.equal(env.panel().hidden, false);

  env.ui.update(consoleToSnapshot(liveExport({ published_at: NOW + 1 }), { nowSec: NOW + 1 }));
  assert.equal(env.panel().hidden, false, 'same session keeps the selection');

  env.ui.update(liveSnapshot({ session: '99'.repeat(32) }));
  assert.equal(env.panel().hidden, true, 'router restart (new session) clears selection');
}));

// ---- 9. Dark + light QA: live-only visual states resolve in both themes ---------------------------------

const CSS = fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'styles.css'), 'utf8');
const tokenBlock = (re) => {
  const m = CSS.match(re);
  assert.ok(m, `token block ${re}`);
  return new Map([...m[1].matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/gi)].map(x => [x[1], x[2].trim()]));
};
const DARK = tokenBlock(/\.obs-root\[data-theme="dark"\],\s*\[data-theme="dark"\]\s*\.obs-root\s*\{([\s\S]*?)\n\}/);
const LIGHT = tokenBlock(/\.obs-root\[data-theme="light"\],\s*\[data-theme="light"\]\s*\.obs-root\s*\{([\s\S]*?)\n\}/);
const lum = (hex) => {
  const v = [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map(c => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
};
const contrast = (a, b) => { const [lo, hi] = [lum(a), lum(b)].sort((x, y) => x - y); return (hi + 0.05) / (lo + 0.05); };

test('dark+light QA: every colour a live node can paint (status dot, attention/error frame, tag inks) resolves in both themes with AA contrast', () => withUi((env) => {
  env.ui.update(liveSnapshot());
  // The live adapter only emits these lifecycle statuses; each must map to a themed token.
  const dot = (id) => env.node(id).children.find(c => c.localName === 'circle').getAttribute('fill');
  assert.equal(dot(C_RUN), 'var(--mint)');
  assert.equal(dot(C_PAUSE), 'var(--amber)');
  assert.equal(dot(C_FAULT), 'var(--exc-red)');
  assert.equal(dot(C_NOHEALTH), 'var(--muted)');

  const used = new Set();
  const scan = (n) => {
    for (const attr of ['fill', 'stroke']) {
      const m = /^var\((--[a-z0-9-]+)\)$/.exec(n.getAttribute?.(attr) ?? '');
      if (m) used.add(m[1]);
    }
    n.children?.forEach(scan);
  };
  scan(env.rootEl);
  assert.ok(used.size >= 6, `live canvas paints themed tokens (${[...used].join(', ')})`);
  for (const tok of used) {
    assert.ok(DARK.has(tok), `dark theme defines ${tok}`);
    assert.ok(LIGHT.has(tok), `light theme defines ${tok}`);
  }

  const bgs = ['--plate-root', '--plate-group', '--plate-cog', '--plate-ext', '--surface-1', '--surface-2'].filter(k => /^#/.test(DARK.get(k) ?? ''));
  for (const [name, map] of [['dark', DARK], ['light', LIGHT]]) {
    for (const fg of ['--ink', '--ink-soft', '--muted']) {
      for (const bg of bgs) {
        if (!/^#/.test(map.get(bg))) continue;
        assert.ok(contrast(map.get(fg), map.get(bg)) >= 4.5, `${name} ${fg} on ${bg}`);
      }
    }
    // Status accents that live nodes use for text/dots must stay legible on the card plate.
    for (const accent of ['--mint', '--amber']) {
      assert.ok(contrast(map.get(accent), map.get('--plate-cog')) >= 3, `${name} ${accent} on plate (non-text 3:1)`);
    }
    assert.ok(contrast(map.get('--card-stroke-attn'), map.get('--plate-cog')) >= 3, `${name} attention frame visible`);
  }
  // The two themes really differ (not one palette pasted twice).
  assert.ok(lum(DARK.get('--bg')) < 0.05 && lum(LIGHT.get('--bg')) > 0.8);
}));

// ---- 10. Demo vs live parity: both feed the same UI contract -----------------------------------------

test('the demo fixture and a live export both normalize and mount through the same entry point', () => withUi((env) => {
  env.ui.update(createDemoSnapshot());
  assert.ok(env.node('alpha.rcv'));
  env.ui.update(liveSnapshot());
  assert.equal(env.node('alpha.rcv'), null);
  assert.ok(env.node(C_RUN));
  assert.ok(Object.keys(demoCogletViews).length > 0);
}));
