import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// ---------------------------------------------------------------------------
// Topbar wiring tests for index.mjs (stream pills, Load/Pure lens, Live/Paused,
// Find, Fit, zoom readout). The DOM stub below is copied from lifecycle.test.mjs
// (that file is intentionally left untouched).
//
// Observability notes:
//  * getActiveStreams() lives on the internal canvas and is not exposed by the
//    public UI handle, and wrapping createCanvas is not allowed. Stream state is
//    therefore asserted through the real canvas's observable effect: the
//    `wire-hidden` class that applyFlowFilter() puts on `.wire-base` paths.
//  * setLoadLens() toggles `style.display` on the load-bar <g> groups (the ones
//    containing the "tok/m" summary text); that is asserted directly.
//  * Fit has no observable output through the stub beyond not throwing (the
//    camera is internal and animation uses a stubbed requestAnimationFrame).
// ---------------------------------------------------------------------------

class StubEvent {
  constructor(type, init = {}) {
    this.type = type;
    this.defaultPrevented = false;
    this.target = null;
    Object.assign(this, init);
  }
  preventDefault() { this.defaultPrevented = true; }
  stopPropagation() {}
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
    this.id = '';
    this.open = false;
  }
  get textContent() { return this.childNodes.map(c => c.textContent).join(''); }
  set textContent(v) { this.replaceChildren(String(v)); }
  setAttribute(k, v) {
    const s = String(v);
    this.attrs.set(k, s);
    if (k === 'class') this.className = s;
    else if (k === 'id') this.id = s;
    else if (k === 'hidden') this.hidden = true;
  }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  removeAttribute(k) { this.attrs.delete(k); }
  hasPointerCapture() { return false; }
  setPointerCapture() {}
  releasePointerCapture() {}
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
  dispatchEvent(ev) {
    ev.target ??= this;
    for (const fn of [...(this.listeners.get(ev.type) || [])]) fn(ev);
    return !ev.defaultPrevented;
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
  querySelectorAll(sel) {
    const out = [];
    const walk = (n) => {
      for (const c of n.children) { if (c._matches(sel)) out.push(c); walk(c); }
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}

// `instanceof HTMLInputElement` is used by index.mjs's keydown handler.
class StubInputElement extends StubElement {
  constructor() { super('input'); this.value = ''; }
}
class StubTextAreaElement extends StubElement {
  constructor() { super('textarea'); this.value = ''; }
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
  const saved = {};
  const globals = {
    window: win,
    document: doc,
    HTMLInputElement: StubInputElement,
    HTMLTextAreaElement: StubTextAreaElement,
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
  };
  for (const [k, v] of Object.entries(globals)) {
    saved[k] = Object.getOwnPropertyDescriptor(globalThis, k);
    Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true });
  }
  return {
    win,
    container: new StubElement('div'),
    restore() {
      for (const [k, d] of Object.entries(saved)) {
        if (d) Object.defineProperty(globalThis, k, d); else delete globalThis[k];
      }
    },
  };
}

// Import after the stub is installed lazily per-test; modules only touch the
// DOM globals inside createObservabilityUI(), so a static import is safe.
const { createObservabilityUI } = await import('../index.mjs');

function mount(options) {
  const env = installDom();
  const ui = createObservabilityUI(env.container, options);
  const rootEl = env.container.children[0];
  return { ...env, ui, rootEl };
}



function withUi(fn) {
  return () => {
    const env = mount();
    try { fn(env); } finally { env.ui.destroy(); env.restore(); }
  };
}

const all = (root, pred) => {
  const out = [];
  const walk = (n) => { for (const c of n.children) { if (pred(c)) out.push(c); walk(c); } };
  walk(root);
  return out;
};
const streamBtn = (rootEl, key) => all(rootEl, n => n.localName === 'button' && n.dataset.stream === key)[0];
const textBtn = (rootEl, text) => all(rootEl, n => n.localName === 'button' && n.textContent === text)[0];
const btnStartingWith = (rootEl, prefix) => all(rootEl, n => n.localName === 'button' && n.textContent.startsWith(prefix))[0];
// The class that draws a button and the aria-pressed that screen readers hear, together.
const shown = b => [b.classList.contains('active'), b.getAttribute('aria-pressed')];
const ON = [true, 'true'], OFF = [false, 'false'];
const wiresOfStream = (rootEl, model, stream) => {
  const ids = new Set(model.edges.filter(e => e.stream === stream).map(e => e.id));
  return all(rootEl, n => n.classList.contains('wire-base') && ids.has(n.dataset.edgeId));
};
// setLoadLens() sets style.display on the load-bar <g> groups registered in
// canvas refs.loadBars. They are untagged, so identify them structurally as
// <g>s with no nested <g> that hold either the "tok/m" summary text or a
// bar-track rect (the three drawNode variants). Wrapper groups that merely
// contain a registered bar are excluded by the no-nested-<g> rule.
const loadBarGroups = (rootEl) => all(rootEl, n => n.localName === 'g'
  && !n.children.some(c => c.localName === 'g')
  && n.children.some(c =>
    (c.localName === 'text' && /tok\/m/.test(c.textContent))
    || (c.localName === 'rect' && c.getAttribute('fill') === 'var(--bar-track)')));
const searchDialog = (rootEl) => all(rootEl, n => n.localName === 'dialog')[0]
  ?? null;

test('stream pills: order, group label, initial active set, and click toggling', withUi(({ ui, rootEl }) => {
  const group = all(rootEl, n => n.getAttribute('aria-label') === 'Visible flow streams')[0];
  assert.ok(group, 'stream group exists');
  assert.equal(group.getAttribute('role'), 'group');
  const btns = group.children.filter(c => c.localName === 'button');
  assert.deepEqual(btns.map(b => b.dataset.stream), ['data', 'policy', 'patches', 'exceptions']);
  assert.deepEqual(btns.map(shown), [ON, ON, ON, OFF]);

  const snapshot = createDemoSnapshot();
  ui.update(snapshot);
  // Real canvas effect, observed via wire-hidden on that stream's wires.
  const exc = () => wiresOfStream(rootEl, modelEdges(snapshot), 'exceptions');
  const data = () => wiresOfStream(rootEl, modelEdges(snapshot), 'data');
  assert.ok(exc().length > 0 && data().length > 0, 'fixture has both streams');
  assert.ok(exc().every(w => w.classList.contains('wire-hidden')), 'exceptions hidden initially');
  assert.ok(data().every(w => !w.classList.contains('wire-hidden')), 'data visible initially');

  const excBtn = streamBtn(rootEl, 'exceptions');
  excBtn.click();
  assert.deepEqual(shown(excBtn), ON);
  assert.ok(exc().every(w => !w.classList.contains('wire-hidden')), 'exceptions now visible');

  const dataBtn = streamBtn(rootEl, 'data');
  dataBtn.click();
  assert.deepEqual(shown(dataBtn), OFF);
  assert.ok(data().every(w => w.classList.contains('wire-hidden')), 'data now hidden');

  dataBtn.click();
  assert.deepEqual(shown(dataBtn), ON);
  assert.ok(data().every(w => !w.classList.contains('wire-hidden')), 'data visible again');
  excBtn.click();
  assert.deepEqual(shown(excBtn), OFF);
  assert.ok(exc().every(w => w.classList.contains('wire-hidden')));
}));

// The demo snapshot's edges carry {id, stream}; that is all the helpers need.
function modelEdges(snapshot) { return { edges: snapshot.edges }; }

test('Load/Pure lens buttons are mutually exclusive and drive load-bar visibility', withUi(({ ui, rootEl }) => {
  const group = all(rootEl, n => n.getAttribute('aria-label') === 'Load indicator lens')[0];
  assert.ok(group);
  const loadBtn = textBtn(group, 'Load');
  const pureBtn = textBtn(group, 'Pure');
  assert.ok(loadBtn && pureBtn);
  assert.deepEqual([loadBtn, pureBtn].map(shown), [ON, OFF]);

  ui.update(createDemoSnapshot());
  const bars = loadBarGroups(rootEl);
  assert.ok(bars.length > 0, 'fixture renders load bars');
  assert.ok(bars.every(g => g.style.display === ''), 'load bars shown initially');

  pureBtn.click();
  assert.deepEqual([loadBtn, pureBtn].map(shown), [OFF, ON]);
  assert.ok(bars.every(g => g.style.display === 'none'), 'Pure hides load bars');

  loadBtn.click();
  assert.deepEqual([loadBtn, pureBtn].map(shown), [ON, OFF]);
  assert.ok(bars.every(g => g.style.display === ''), 'Load restores load bars');
}));

test('Load/Pure shows only while the drawn snapshot has load, and keeps the choice', withUi(({ ui, rootEl }) => {
  const group = all(rootEl, n => n.getAttribute('aria-label') === 'Load indicator lens')[0];
  const withLoad = () => {
    const next = snap('running');
    next.root.children[0].load = { tokensPerMin: 10, runsPerMin: 1 };
    return next;
  };
  assert.equal(group.style.display, 'none', 'nothing drawn yet');
  ui.update(snap('idle'));
  assert.equal(group.style.display, 'none', 'no node has load');
  ui.update(withLoad());
  assert.equal(group.style.display, '', 'the stylesheet decides again');

  textBtn(group, 'Pure').click();
  ui.update(snap('idle'));
  assert.equal(group.style.display, 'none');
  ui.update(withLoad());
  assert.equal(group.style.display, '');
  assert.deepEqual([textBtn(group, 'Load'), textBtn(group, 'Pure')].map(shown), [OFF, ON]);
  const bars = loadBarGroups(rootEl);
  assert.ok(bars.length > 0 && bars.every(g => g.style.display === 'none'), 'still Pure');

  pressLive(rootEl);
  ui.update(snap('idle'));
  assert.equal(group.style.display, '', 'a held snapshot is not drawn yet');
  pressLive(rootEl);
  assert.equal(group.style.display, 'none');

  ui.update(withLoad());
  ui.update(null);
  assert.equal(group.style.display, 'none', 'an invalid snapshot leaves no load');
}));

// A snapshot with one wire of each of `streams`.
const wired = (...streams) => ({
  ...snap('running'),
  edges: streams.map(stream => ({ id: stream, source: 'a', target: 'b', stream })),
});
const streamGroupOf = rootEl => all(rootEl, n => n.getAttribute('aria-label') === 'Visible flow streams')[0];
// The streams whose buttons are on the bar.
const offered = rootEl => (streamGroupOf(rootEl).style.display === 'none' ? []
  : streamGroupOf(rootEl).children.filter(b => b.style.display !== 'none').map(b => b.dataset.stream));

test('a stream button shows only while the drawn snapshot has a wire of its stream', withUi(({ ui, rootEl }) => {
  assert.deepEqual(offered(rootEl), [], 'nothing drawn yet');
  ui.update(snap('idle'));
  assert.deepEqual(offered(rootEl), [], 'no wires');
  ui.update(wired('data', 'policy'));
  assert.deepEqual(offered(rootEl), ['data', 'policy']);
  assert.equal(streamGroupOf(rootEl).style.display, '', 'the stylesheet decides again');
  ui.update(wired('data', 'patches', 'exceptions'));
  assert.deepEqual(offered(rootEl), ['data', 'patches', 'exceptions']);

  pressLive(rootEl);
  ui.update(wired('policy'));
  assert.deepEqual(offered(rootEl), ['data', 'patches', 'exceptions'], 'a held snapshot is not drawn yet');
  pressLive(rootEl);
  assert.deepEqual(offered(rootEl), ['policy']);

  ui.update(null);
  assert.deepEqual(offered(rootEl), [], 'an invalid snapshot leaves no wires');
}));

test('a hidden stream keeps its choice, saved and drawn', () => {
  const saved = new Map();
  const before = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: { getItem: k => saved.get(k) ?? null, setItem: (k, v) => saved.set(k, v) },
  });
  const { ui, rootEl, restore } = mount();
  try {
    ui.update(wired('data', 'patches', 'exceptions'));
    streamBtn(rootEl, 'exceptions').click();
    streamBtn(rootEl, 'patches').click();
    const choice = saved.get('coglet-console-streams');
    ui.update(wired('data'));
    assert.deepEqual(offered(rootEl), ['data']);
    assert.equal(saved.get('coglet-console-streams'), choice);
    streamBtn(rootEl, 'data').click(); // another choice saves the hidden ones as they were
    assert.deepEqual(JSON.parse(saved.get('coglet-console-streams')),
      { data: false, policy: true, patches: false, exceptions: true });

    const next = wired('data', 'patches', 'exceptions');
    ui.update(next);
    assert.deepEqual(['patches', 'exceptions'].map(k => shown(streamBtn(rootEl, k))), [OFF, ON]);
    const hidden = stream => wiresOfStream(rootEl, next, stream).map(w => w.classList.contains('wire-hidden'));
    assert.deepEqual([hidden('patches'), hidden('exceptions')], [[true], [false]]);
  } finally {
    ui.destroy();
    restore();
    if (before) Object.defineProperty(globalThis, 'localStorage', before); else delete globalThis.localStorage;
  }
});

test('the focus of a stream button that goes away stays on the bar', withUi(({ ui, rootEl }) => {
  let focused = null;
  rootEl.getRootNode = () => ({ activeElement: focused });
  for (const b of [streamBtn(rootEl, 'data'), streamBtn(rootEl, 'exceptions'), btnStartingWith(rootEl, 'Find')]) {
    b.focus = () => { focused = b; };
  }
  ui.update(wired('data', 'exceptions'));
  streamBtn(rootEl, 'exceptions').focus();
  ui.update(wired('data', 'exceptions'));
  assert.equal(focused, streamBtn(rootEl, 'exceptions'), 'the button is still there');
  ui.update(wired('data'));
  assert.equal(focused, streamBtn(rootEl, 'data'));
  ui.update(snap('idle'));
  assert.equal(focused, btnStartingWith(rootEl, 'Find'));
}));

test('Live button toggles aria-pressed, label and root .paused class', withUi(({ rootEl }) => {
  const live = btnStartingWith(rootEl, '\u25c9 Live');
  assert.ok(live, 'Live button exists');
  assert.equal(live.getAttribute('aria-pressed'), 'true');
  assert.equal(live.textContent, '\u25c9 Live');
  assert.ok(!rootEl.classList.contains('paused'));

  live.click();
  assert.equal(live.getAttribute('aria-pressed'), 'false');
  assert.equal(live.textContent, '\u23f8 Paused');
  assert.ok(rootEl.classList.contains('paused'));

  live.click();
  assert.equal(live.getAttribute('aria-pressed'), 'true');
  assert.equal(live.textContent, '\u25c9 Live');
  assert.ok(!rootEl.classList.contains('paused'));
}));

// A small tree whose coglets all have one status, so that a later snapshot is told apart.
const snap = (status, { scope = 's', kids = ['a', 'b'] } = {}) => ({
  scope, edges: [],
  root: { id: 'r', label: 'r', kind: 'cogent', status: 'healthy',
    children: kids.map(id => ({ id, label: id, kind: 'coglet', status })) },
});
const withClass = (root, name) => all(root, n => n.classList.contains(name));
const card = (rootEl, id) => withClass(rootEl, 'node-box').find(n => n.dataset.nodeId === id);
const cards = rootEl => withClass(rootEl, 'node-box').map(n => n.getAttribute('aria-label'));
const details = rootEl => {
  const panel = withClass(rootEl, 'obs-panel')[0];
  return panel.hidden ? null : withClass(panel, 'sp-status')[0].textContent;
};
const pressLive = rootEl => (btnStartingWith(rootEl, '\u25c9 Live') ?? btnStartingWith(rootEl, '\u23f8 Paused')).click();

test('Paused holds the map and the details; Live shows the newest snapshot', withUi(({ ui, rootEl }) => {
  ui.update(snap('idle'));
  card(rootEl, 'a').click();
  pressLive(rootEl);
  ui.update(snap('error', { kids: ['a', 'c'] }));
  ui.update(snap('running', { kids: ['a', 'c'] }));
  assert.deepEqual(cards(rootEl), ['r, status healthy', 'a, status idle', 'b, status idle']);
  assert.equal(details(rootEl), 'Status: idle');
  card(rootEl, 'b').click(); // selecting works on what is held
  assert.equal(details(rootEl), 'Status: idle');
  assert.equal(ui.select('c'), false, 'not on the held map yet');

  pressLive(rootEl);
  assert.deepEqual(cards(rootEl), ['r, status healthy', 'a, status running', 'c, status running']);
  assert.equal(details(rootEl), null, 'the selected node is gone');
}));

test('Live brings the open details up to date', withUi(({ ui, rootEl }) => {
  ui.update(snap('idle'));
  card(rootEl, 'a').click();
  pressLive(rootEl);
  ui.update(snap('running'));
  assert.equal(details(rootEl), 'Status: idle');
  pressLive(rootEl);
  assert.equal(details(rootEl), 'Status: running');
}));

test('a new scope is shown at once while paused, and is then held', withUi(({ ui, rootEl }) => {
  ui.update(snap('idle'));
  card(rootEl, 'a').click();
  pressLive(rootEl);
  ui.update(snap('error')); // held, and dropped with its scope
  ui.update(snap('running', { scope: 't', kids: ['c'] }));
  assert.deepEqual(cards(rootEl), ['r, status healthy', 'c, status running']);
  assert.equal(details(rootEl), null);
  ui.update(snap('idle', { scope: 't', kids: ['c'] }));
  assert.deepEqual(cards(rootEl), ['r, status healthy', 'c, status running']);
  pressLive(rootEl);
  assert.deepEqual(cards(rootEl), ['r, status healthy', 'c, status idle']);
}));

test('an invalid snapshot clears a paused view at once', withUi(({ ui, rootEl }) => {
  ui.update(snap('idle'));
  card(rootEl, 'a').click();
  pressLive(rootEl);
  ui.update(snap('error'));
  ui.update(null);
  assert.deepEqual(cards(rootEl), []);
  assert.equal(details(rootEl), null);
  pressLive(rootEl);
  assert.deepEqual(cards(rootEl), [], 'the held snapshot does not come back');
  pressLive(rootEl);
  ui.update(snap('running'));
  assert.deepEqual(cards(rootEl), ['r, status healthy', 'a, status running', 'b, status running']);
}));

test('a row of the paused table that is gone opens nothing', withUi(({ ui, rootEl }) => {
  ui.update(snap('idle'));
  textBtn(rootEl, 'Table').click();
  const body = withClass(rootEl, 'tp-body')[0];
  const row = id => withClass(body, 'tp-row').find(n => n.dataset.nodeId === id);
  const press = id => body.dispatchEvent(new StubEvent('click', { target: row(id) }));
  pressLive(rootEl);
  ui.update(snap('idle', { kids: ['a'] }));
  press('b');
  assert.equal(details(rootEl), null);
  press('a');
  assert.equal(details(rootEl), 'Status: idle');
  pressLive(rootEl);
  assert.equal(row('b'), undefined);
}));

test('Find button is a no-op before a model exists and opens search after update()', withUi(({ ui, rootEl }) => {
  const find = btnStartingWith(rootEl, 'Find');
  assert.ok(find, 'Find button exists');
  const dlg = searchDialog(rootEl);
  assert.ok(dlg, 'search dialog exists in the root');
  assert.equal(dlg.open, false);

  assert.doesNotThrow(() => find.click());
  assert.equal(dlg.open, false, 'no dialog before a model is supplied');

  ui.update(createDemoSnapshot());
  find.click();
  assert.equal(dlg.open, true, 'search dialog opens once a model is present');
}));

test('Fit button does not throw before or after update()', withUi(({ ui, rootEl }) => {
  const fit = btnStartingWith(rootEl, 'Fit');
  assert.ok(fit, 'Fit button exists');
  assert.doesNotThrow(() => fit.click());
  ui.update(createDemoSnapshot());
  assert.doesNotThrow(() => fit.click());
  // Camera/animation state is internal to the canvas; nothing further is
  // observable through the stub (requestAnimationFrame is a no-op).
}));

test('zoom readout shows a percentage after update()', withUi(({ ui, rootEl }) => {
  const readout = all(rootEl, n => n.localName === 'output' && n.classList.contains('obs-zoom'))[0];
  assert.ok(readout, 'zoom readout exists');
  assert.match(readout.textContent, /^\d+%$/);
  ui.update(createDemoSnapshot());
  assert.match(readout.textContent, /^\d+%$/);
}));

test('the host is told when Live drops a node that was selected while paused', () => {
  const told = [];
  const { ui, rootEl, restore } = mount({ onSelectionChange: ids => told.push(ids) });
  try {
    ui.update(snap('idle'));
    pressLive(rootEl);
    ui.update(snap('idle', { kids: ['a'] }));
    assert.equal(ui.select('b'), true, 'still on the held map');
    assert.deepEqual(told, [['b']]);
    pressLive(rootEl);
    assert.deepEqual(told, [['b'], []]);
  } finally { ui.destroy(); restore(); }
});
