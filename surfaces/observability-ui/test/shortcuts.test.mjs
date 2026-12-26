import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// Pins the window-level keyboard shortcuts wired in index.mjs (onKeyDown):
//   f/F fit, '/', Cmd/Ctrl+K and Cmd/Ctrl+F find, Escape closes search, or else clears the selection,
//   '/' with Ctrl/Meta/Alt and f/F with Alt, Cmd+Ctrl or Shift+Cmd/Ctrl are left to the browser,
//   f/F does nothing while the Find dialog is open,
//   and all but Escape are ignored while typing in an input/textarea or on a select,
//   +, - and the arrows move the camera of the map (canvas.zoomBy / panBy), and are left alone elsewhere.
//   closing the details gives the keyboard focus back to the table or to the card, without moving the camera.
// The DOM stub below is a copy of the installDom()/Stub* pattern from lifecycle.test.mjs.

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

// What has the keyboard focus. As in a browser, a hidden element cannot take it or keep it.
let active = null;
const onScreen = (node) => {
  for (let n = node; n instanceof StubElement; n = n.parentNode) if (n.hidden || n.style.display === 'none') return false;
  return true;
};

class StubElement extends StubNode {
  constructor(tag, ns = null) {
    super();
    this.tagName = tag.toUpperCase();
    this.localName = tag;
    this.namespaceURI = ns;
    this.attrs = new Map();
    this.listeners = new Map();
    this.captures = new Map();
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
    else if (k.startsWith('data-')) this.dataset[k.slice(5)] = s;
  }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  removeAttribute(k) { this.attrs.delete(k); }
  hasPointerCapture() { return false; }
  setPointerCapture() {}
  releasePointerCapture() {}
  getBoundingClientRect() { return { left: 0, top: 0, right: 1200, bottom: 800, width: 1200, height: 800 }; }
  addEventListener(type, fn, capture) {
    const map = capture === true ? this.captures : this.listeners;
    if (!map.has(type)) map.set(type, []);
    map.get(type).push(fn);
  }
  removeEventListener(type, fn, capture) {
    const list = (capture === true ? this.captures : this.listeners).get(type) || [];
    const i = list.indexOf(fn);
    if (i >= 0) list.splice(i, 1);
  }
  dispatchEvent(ev) {
    ev.target ??= this;
    for (const fn of [...(this.listeners.get(ev.type) || [])]) fn(ev);
    return !ev.defaultPrevented;
  }
  click() { this.dispatchEvent(new StubEvent('click')); }
  // A focus event is heard by capturing ancestors first, which may stop it, and does not bubble.
  focus() {
    if (active === this || !onScreen(this)) return;
    active = this;
    let stopped = false;
    const ev = new StubEvent('focus', { target: this, stopPropagation: () => { stopped = true; } });
    const above = [];
    for (let n = this.parentNode; n instanceof StubElement; n = n.parentNode) above.unshift(n);
    for (const n of above) for (const fn of [...(n.captures.get('focus') || [])]) fn(ev);
    if (!stopped) this.dispatchEvent(ev);
  }
  contains(node) {
    for (let n = node; n; n = n.parentNode) if (n === this) return true;
    return false;
  }
  getRootNode() { return { activeElement: active && onScreen(active) ? active : null }; }
  matches(sel) { return sel === ':focus-visible' && active === this; }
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

// `instanceof HTMLInputElement` / `HTMLTextAreaElement` is used by index.mjs's keydown handler.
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
  // Count animation-frame requests: canvas.fitWholePicture(true) schedules one when a model is loaded.
  const raf = { calls: 0, queue: [] };
  const globals = {
    window: win,
    document: doc,
    HTMLInputElement: StubInputElement,
    HTMLTextAreaElement: StubTextAreaElement,
    requestAnimationFrame: (cb) => { raf.calls++; raf.queue.push(cb); return 1; },
    cancelAnimationFrame: () => {},
  };
  for (const [k, v] of Object.entries(globals)) {
    saved[k] = Object.getOwnPropertyDescriptor(globalThis, k);
    Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true });
  }
  return {
    win,
    raf,
    container: new StubElement('div'),
    restore() {
      for (const [k, d] of Object.entries(saved)) {
        if (d) Object.defineProperty(globalThis, k, d); else delete globalThis[k];
      }
    },
  };
}

const { createObservabilityUI } = await import('../index.mjs');

function mount(options) {
  active = null;
  const env = installDom();
  const ui = createObservabilityUI(env.container, options);
  const rootEl = env.container.children[0];
  const dlg = rootEl.querySelector('dialog');
  const panelEl = rootEl.querySelector('.obs-panel');
  const press = (key, init = {}, target = new StubElement('div')) => {
    const e = new StubEvent('keydown', { key, target, ...init });
    env.win.fire('keydown', e);
    return e;
  };
  return { ...env, ui, rootEl, dlg, panelEl, press };
}

function withUi(fn, { snapshot = true } = {}) {
  const env = mount();
  try {
    if (snapshot) env.ui.update(createDemoSnapshot());
    fn(env);
  } finally {
    env.ui.destroy();
    env.restore();
  }
}

const select = (env) => env.rootEl.querySelector('[data-node-id="alpha.rcv"]').click();

// The camera as drawn: runs the pending frames, then reads the transform of the world.
function camera(env) {
  for (const cb of env.raf.queue.splice(0)) cb(0);
  const world = env.rootEl.querySelector('.obs-canvas').children[1];
  const [x, y, z] = world.getAttribute('transform').match(/-?[\d.]+/g).map(Number);
  return { x, y, z };
}
const CAMERA_KEYS = ['+', '-', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'];

test('+ and - zoom around the middle of the map, also with Shift for +', () => {
  withUi((env) => {
    for (const [key, factor, init] of [['+', 1.25, {}], ['+', 1.25, { shiftKey: true }], ['-', 0.8, {}]]) {
      const a = camera(env);
      assert.equal(env.press(key, init).defaultPrevented, true, `${key} is prevented`);
      const b = camera(env);
      assert.ok(Math.abs(b.z - a.z * factor) < 1e-3, `${key}: ${a.z} -> ${b.z}`);
      // The stub's viewport is 1200 x 800: the point of the world in its middle stays there.
      for (const [axis, mid] of [['x', 600], ['y', 400]]) {
        assert.ok(Math.abs((mid - a[axis]) / a.z - (mid - b[axis]) / b.z) < 0.2, `${key} keeps ${axis}`);
      }
    }
  });
});

test('+ and - stay within the zoom limits', () => {
  withUi((env) => {
    for (const [key, limit] of [['+', 5.5], ['-', 0.14]]) {
      for (let i = 0; i < 40; i++) env.press(key);
      assert.equal(camera(env).z, limit);
    }
  });
});

test('each arrow key moves the view its way by a fixed step', () => {
  withUi((env) => {
    for (const [key, dx, dy] of [['ArrowLeft', 80, 0], ['ArrowRight', -80, 0], ['ArrowUp', 0, 80], ['ArrowDown', 0, -80]]) {
      const a = camera(env);
      assert.equal(env.press(key).defaultPrevented, true, `${key} is prevented`);
      const b = camera(env);
      assert.ok(Math.abs(b.x - a.x - dx) < 0.02 && Math.abs(b.y - a.y - dy) < 0.02, `${key}: ${JSON.stringify([a, b])}`);
      assert.equal(b.z, a.z);
    }
  });
});

/** Every camera key, pressed like this, is left to the browser and moves nothing. */
function assertStill(env, what, init = {}, target = undefined) {
  const before = camera(env);
  for (const key of CAMERA_KEYS) {
    assert.equal(env.press(key, init, target).defaultPrevented, false, `${what}: ${key} not prevented`);
    assert.deepEqual(camera(env), before, `${what}: ${key} moves nothing`);
  }
}

test('camera keys with ctrl, meta or alt are left to the browser, as are arrows and - with shift', () => {
  withUi((env) => {
    for (const init of [{ ctrlKey: true }, { metaKey: true }, { altKey: true }, { ctrlKey: true, shiftKey: true }, { metaKey: true, shiftKey: true }]) {
      assertStill(env, JSON.stringify(init), init);
    }
    const before = camera(env);
    for (const key of CAMERA_KEYS.filter(k => k !== '+')) {
      assert.equal(env.press(key, { shiftKey: true }).defaultPrevented, false, `shift ${key}`);
    }
    assert.deepEqual(camera(env), before);
  });
});

test('camera keys are ignored in a field, on a resize edge and in the details panel', () => {
  withUi((env) => {
    select(env);
    const sideEdge = env.panelEl.querySelector('.obs-edge');
    const mapEdge = env.rootEl.querySelector('.obs-minimap').querySelector('.obs-edge');
    assert.ok(sideEdge && mapEdge);
    for (const [what, target] of [
      ['input', new StubInputElement()], ['textarea', new StubTextAreaElement()], ['select', new StubElement('select')],
      ['edge of the details', sideEdge], ['edge of the small map', mapEdge],
      ['details', env.panelEl], ['button in the details', env.panelEl.querySelector('.sp-close')],
    ]) assertStill(env, what, {}, target);
  });
});

test('camera keys are ignored while Find is open and in the table', () => {
  withUi((env) => {
    env.press('/');
    assertStill(env, 'Find', {}, env.dlg.querySelector('.obs-search-item'));
    env.press('Escape');
    env.rootEl.querySelector('.obs-view-toggle').click();
    assertStill(env, 'table');
  });
});

test('camera keys are left to the browser while there is no map', () => {
  withUi((env) => {
    for (const key of CAMERA_KEYS) assert.equal(env.press(key).defaultPrevented, false, key);
  }, { snapshot: false });
});

test("'f' and 'F' preventDefault and fit the whole picture", () => {
  withUi((env) => {
    for (const key of ['f', 'F']) {
      const before = env.raf.calls;
      const e = env.press(key);
      assert.equal(e.defaultPrevented, true, `${key} is prevented`);
      assert.equal(env.raf.calls, before + 1, `${key} starts the animated fit`);
    }
  });
});

test("'/' with ctrl, meta or alt and other chords with 'f' are left to the browser", () => {
  withUi((env) => {
    const before = env.raf.calls;
    const both = { ctrlKey: true, metaKey: true };
    const chords = [
      ...[{ ctrlKey: true }, { metaKey: true }, { altKey: true }, both].map(init => ['/', init]),
      ...[
        { altKey: true }, both,
        { metaKey: true, altKey: true }, { ctrlKey: true, altKey: true },
        { metaKey: true, shiftKey: true }, { ctrlKey: true, shiftKey: true },
      ].flatMap(init => [['f', init], ['F', init]]),
    ];
    for (const [key, init] of chords) {
      const e = env.press(key, init);
      assert.equal(e.defaultPrevented, false, `${key} ${JSON.stringify(init)} not prevented`);
    }
    assert.equal(env.raf.calls, before, 'no fit animation');
    assert.equal(env.dlg.open, false, 'search stays closed');
  });
});

test("'f' still preventDefaults before any model is supplied (fit is a no-op)", () => {
  withUi((env) => {
    const before = env.raf.calls;
    const e = env.press('f');
    assert.equal(e.defaultPrevented, true);
    assert.equal(env.raf.calls, before, 'no model -> no fit animation');
  }, { snapshot: false });
});

test("'/' preventDefaults and opens search once a model has been supplied", () => {
  withUi((env) => {
    assert.equal(env.dlg.open, false);
    const e = env.press('/');
    assert.equal(e.defaultPrevented, true);
    assert.equal(env.dlg.open, true);
  });
});

test('ctrl+k, meta+k (and uppercase K) preventDefault and open search', () => {
  for (const init of [{ ctrlKey: true }, { metaKey: true }]) {
    for (const key of ['k', 'K']) {
      withUi((env) => {
        const e = env.press(key, init);
        assert.equal(e.defaultPrevented, true, `${JSON.stringify(init)} ${key}`);
        assert.equal(env.dlg.open, true, `${JSON.stringify(init)} ${key} opens search`);
      });
    }
  }
});

test('ctrl+f and meta+f (and uppercase F) preventDefault and open search, without a fit', () => {
  for (const init of [{ ctrlKey: true }, { metaKey: true }]) {
    for (const key of ['f', 'F']) {
      withUi((env) => {
        const before = env.raf.calls;
        const e = env.press(key, init);
        assert.equal(e.defaultPrevented, true, `${JSON.stringify(init)} ${key}`);
        assert.equal(env.dlg.open, true, `${JSON.stringify(init)} ${key} opens search`);
        assert.equal(env.raf.calls, before, 'no fit animation');
      });
    }
  }
});

test('in the table, ctrl/meta+k and ctrl/meta+f focus the filter and not the dialog', () => {
  withUi((env) => {
    env.rootEl.querySelector('.obs-view-toggle').click();
    const filter = env.rootEl.querySelector('.tp-filter');
    let focused = 0;
    filter.focus = () => { focused++; };
    filter.select = () => {};
    for (const init of [{ ctrlKey: true }, { metaKey: true }]) {
      for (const key of ['k', 'f']) {
        const before = focused;
        const e = env.press(key, init);
        assert.equal(e.defaultPrevented, true, `${JSON.stringify(init)} ${key}`);
        assert.equal(focused, before + 1, `${JSON.stringify(init)} ${key} focuses the filter`);
      }
    }
    assert.equal(env.dlg.open, false);
  });
});

test("'f' and 'F' on a result row of the Find dialog leave the map alone", () => {
  withUi((env) => {
    env.press('/');
    const row = env.dlg.querySelector('.obs-search-item');
    for (const key of ['f', 'F']) {
      const before = env.raf.calls;
      env.press(key, {}, row);
      assert.equal(env.raf.calls, before, `${key} does not fit`);
      assert.equal(env.dlg.open, true);
    }
  });
});

test("a bare 'k' (no modifier) does nothing", () => {
  withUi((env) => {
    const e = env.press('k');
    assert.equal(e.defaultPrevented, false);
    assert.equal(env.dlg.open, false);
  });
});

test("'/' and ctrl/meta+k preventDefault but do not open search before update() supplies a model", () => {
  withUi((env) => {
    for (const [key, init] of [['/', {}], ['k', { ctrlKey: true }], ['k', { metaKey: true }], ['f', { ctrlKey: true }], ['f', { metaKey: true }]]) {
      const e = env.press(key, init);
      assert.equal(e.defaultPrevented, true, `${key} ${JSON.stringify(init)} prevented`);
      assert.equal(env.dlg.open, false, `${key} ${JSON.stringify(init)} cannot open without a model`);
    }
  }, { snapshot: false });
});

test('search does not open after an invalid snapshot clears the model', () => {
  withUi((env) => {
    env.ui.update(null);
    const e = env.press('/');
    assert.equal(e.defaultPrevented, true);
    assert.equal(env.dlg.open, false);
  });
});

test("an <input>, <textarea> or <select> target ignores '/', 'f' and ctrl+k (no preventDefault, no side effects)", () => {
  withUi((env) => {
    for (const target of [new StubInputElement(), new StubTextAreaElement(), new StubElement('select')]) {
      const before = env.raf.calls;
      for (const [key, init] of [['/', {}], ['f', {}], ['F', {}], ['k', { ctrlKey: true }], ['k', { metaKey: true }], ['f', { ctrlKey: true }], ['f', { metaKey: true }]]) {
        const e = env.press(key, init, target);
        assert.equal(e.defaultPrevented, false, `${target.localName}: ${key} ${JSON.stringify(init)} not prevented`);
      }
      assert.equal(env.dlg.open, false, `${target.localName}: search stays closed`);
      assert.equal(env.raf.calls, before, `${target.localName}: no fit animation`);
    }
  });
});

test('Escape on an input/textarea/select closes search but keeps the selection', () => {
  for (const newTarget of [() => new StubInputElement(), () => new StubTextAreaElement(), () => new StubElement('select')]) {
    withUi((env) => {
      select(env);
      assert.equal(env.panelEl.hidden, false, 'a node is selected');
      env.press('/');
      assert.equal(env.dlg.open, true);

      const e = env.press('Escape', {}, newTarget());
      assert.equal(env.dlg.open, false, 'search closed');
      assert.equal(e.defaultPrevented, false, 'Escape is never prevented');
      assert.equal(env.panelEl.hidden, false, 'selection is NOT cleared while typing');
    });
  }
});

test('Escape on a result row only closes search; the next Escape clears the selection', () => {
  withUi((env) => {
    select(env);
    assert.equal(env.panelEl.hidden, false);
    env.press('/');
    assert.equal(env.dlg.open, true);

    const e = env.press('Escape', {}, env.dlg.querySelector('.obs-search-item'));
    assert.equal(env.dlg.open, false, 'search closed');
    assert.equal(env.panelEl.hidden, false, 'selection kept');
    assert.equal(e.defaultPrevented, false);

    env.press('Escape');
    assert.equal(env.panelEl.hidden, true, 'selection cleared, panel hidden');
  });
});

test('Escape with nothing open or selected is harmless', () => {
  withUi((env) => {
    const e = env.press('Escape');
    assert.equal(e.defaultPrevented, false);
    assert.equal(env.dlg.open, false);
    assert.equal(env.panelEl.hidden, true);
  });
});

test('unrelated keys are ignored on a non-input target', () => {
  withUi((env) => {
    const before = env.raf.calls;
    for (const [key, init] of [['a', {}], ['Enter', {}], ['x', { ctrlKey: true }]]) {
      const e = env.press(key, init);
      assert.equal(e.defaultPrevented, false, `${key} not prevented`);
    }
    assert.equal(env.dlg.open, false);
    assert.equal(env.raf.calls, before);
  });
});

// ---- Closing the details -------------------------------------------------------

const card = (env, id) => env.rootEl.querySelector(`[data-node-id="${id}"]`);
const focusNow = env => env.rootEl.getRootNode().activeElement;
/** The two ways a person closes the details with the keyboard. */
const CLOSERS = [
  ['the x button', env => env.panelEl.querySelector('.sp-close').click()],
  ['Escape', env => env.press('Escape', {}, focusNow(env))],
];
/** Puts the focus on the close button of the open details. */
function enterDetails(env) {
  assert.equal(env.panelEl.hidden, false, 'the details are open');
  const close = env.panelEl.querySelector('.sp-close');
  close.focus();
  assert.equal(focusNow(env), close);
}

test('closing the details of the table gives the focus back to its grid', () => {
  for (const [what, shut] of CLOSERS) {
    withUi((env) => {
      env.rootEl.querySelector('.obs-view-toggle').click();
      const grid = env.rootEl.querySelector('.tp-grid');
      grid.scrollTop = 0; // a browser has a number here
      grid.focus();
      for (const key of ['ArrowDown', 'Enter']) grid.dispatchEvent(new StubEvent('keydown', { key }));
      enterDetails(env);
      shut(env);
      assert.equal(env.panelEl.hidden, true, what);
      assert.equal(focusNow(env), grid, what);
    });
  }
});

test('closing the details on the map gives the focus back to the card, and the camera stays', () => {
  for (const [what, shut] of CLOSERS) {
    withUi((env) => {
      card(env, 'alpha').click();
      for (let i = 0; i < 30; i++) env.press('ArrowLeft'); // the card is far off screen now
      enterDetails(env);
      const before = camera(env);
      shut(env);
      assert.equal(env.panelEl.hidden, true, what);
      assert.equal(focusNow(env), card(env, 'alpha'), what);
      assert.deepEqual(camera(env), before, what);
      // Coming to the card by the keyboard afterwards still brings it into view.
      env.rootEl.querySelector('.obs-find').focus();
      card(env, 'alpha').focus();
      assert.notDeepEqual(camera(env), before, `${what}: later focus reveals again`);
    });
  }
});

test('a card that is not drawn or gone leaves the focus to what it was inside of', () => {
  withUi((env) => {
    card(env, 'alpha.rcv').click();
    for (let i = 0; i < 20; i++) env.press('-'); // so far out that only the outer cards are drawn
    camera(env);
    enterDetails(env);
    env.press('Escape', {}, focusNow(env));
    assert.equal(focusNow(env), card(env, 'alpha'));
  });
  withUi((env) => {
    card(env, 'alpha.rcv').click();
    enterDetails(env);
    const next = createDemoSnapshot();
    const drop = (n) => {
      if (n.children) n.children = n.children.filter(c => c.id !== 'alpha.rcv').map(drop);
      return n;
    };
    drop(next.root);
    next.edges = next.edges.filter(e => e.source !== 'alpha.rcv' && e.target !== 'alpha.rcv');
    env.ui.update(next);
    assert.equal(env.panelEl.hidden, true);
    assert.equal(card(env, 'alpha.rcv'), null);
    assert.equal(focusNow(env), card(env, 'alpha'));
  });
});

test('with no card left to take it, the focus goes to Find', () => {
  withUi((env) => {
    select(env);
    enterDetails(env);
    env.ui.update(null);
    assert.equal(focusNow(env), env.rootEl.querySelector('.obs-find'));
  });
});

test("'Up to' keeps the focus in the details: on the next 'Up to', then on the heading", () => {
  for (const table of [false, true]) {
    withUi((env) => {
      if (table) env.rootEl.querySelector('.obs-view-toggle').click();
      env.ui.select('alpha.rcv');
      const up = () => env.panelEl.querySelector('[data-focus="up"]');
      let presses = 0;
      for (let button = up(); button; button = up()) {
        button.focus();
        button.click();
        presses++;
        assert.equal(focusNow(env), up() ?? env.panelEl.querySelector('h2'), `table ${table}, press ${presses}`);
        assert.ok(env.panelEl.contains(focusNow(env)));
      }
      assert.ok(presses > 1, 'both places were reached');
    });
  }
});

test("'Up to' leaves a focus that the host has put elsewhere", () => {
  let elsewhere = null;
  const env = mount({ onSelectionChange: () => elsewhere?.focus() });
  try {
    env.ui.update(createDemoSnapshot());
    env.ui.select('alpha.rcv');
    const up = env.panelEl.querySelector('[data-focus="up"]');
    up.focus();
    elsewhere = env.rootEl.querySelector('.obs-find');
    up.click();
    assert.equal(focusNow(env), elsewhere);
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('closing the details leaves a focus held elsewhere alone', () => {
  for (const table of [false, true]) {
    withUi((env) => {
      select(env);
      if (table) env.rootEl.querySelector('.obs-view-toggle').click();
      const elsewhere = env.rootEl.querySelector('.obs-view-toggle');
      elsewhere.focus();
      env.press('Escape', {}, elsewhere);
      assert.equal(env.panelEl.hidden, true);
      assert.equal(focusNow(env), elsewhere);
    });
  }
});
