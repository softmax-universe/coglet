// Table or Map, the stream filters and Load/Pure are still there at the next start.
import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';

// The DOM stub of lifecycle.test.mjs.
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
  removeAttribute(k) { this.attrs.delete(k); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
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

const { createObservabilityUI } = await import('../index.mjs');

const VIEW = 'coglet-console-view', STREAMS = 'coglet-console-streams', LENS = 'coglet-console-lens';
const DEFAULT_STREAMS = { data: true, policy: true, patches: true, exceptions: false };

/** A new start with what is in `storage`, an object with getItem and setItem; `act` gets the page. */
function start(storage, options, act) {
  const before = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true });
  const env = installDom();
  try {
    const ui = createObservabilityUI(env.container, options);
    const root = env.container.children[0];
    const buttons = root.querySelectorAll('button');
    const button = text => buttons.find(b => b.textContent === text);
    const stream = key => root.querySelector(`[data-stream="${key}"]`);
    const pressed = b => b.getAttribute('aria-pressed') === 'true';
    try {
      act({
        ui, root, button, stream,
        toggle: () => root.querySelector('.obs-view-toggle').click(),
        view: () => (root.querySelector('.obs-table').hidden ? 'map' : 'table'),
        streams: () => Object.fromEntries(Object.keys(DEFAULT_STREAMS).map(k => [k, pressed(stream(k))])),
        lens: () => [pressed(button('Load')), pressed(button('Pure'))],
        live: () => pressed(button('\u25c9 Live') ?? button('\u23f8 Paused')),
      });
    } finally {
      ui.destroy();
    }
  } finally {
    env.restore();
    if (before) Object.defineProperty(globalThis, 'localStorage', before); else delete globalThis.localStorage;
  }
}

function memory(entries = {}) {
  const map = new Map(Object.entries(entries));
  return { map, getItem: k => map.get(k) ?? null, setItem: (k, v) => map.set(k, String(v)), removeItem: k => map.delete(k) };
}

const wire = (root) => root.querySelectorAll('path')
  .filter(p => p.classList.contains('wire-base') && p.getAttribute('stroke-dasharray') === '6 4');

test('the view, the stream filters and Load/Pure are kept for the next start', () => {
  const storage = memory();
  start(storage, { overview: true }, page => {
    assert.equal(page.view(), 'table');
    assert.deepEqual(page.streams(), DEFAULT_STREAMS);
    assert.deepEqual(page.lens(), [true, false]);
    assert.equal(storage.map.size, 0, 'the defaults are not a choice');
    page.toggle();
    page.stream('exceptions').click();
    page.stream('data').click();
    page.button('Pure').click();
    assert.deepEqual([...storage.map.keys()].sort(), [LENS, STREAMS, VIEW]);
  });
  start(storage, { overview: true }, page => {
    assert.equal(page.view(), 'map');
    assert.deepEqual(page.streams(), { data: false, policy: true, patches: true, exceptions: true });
    assert.deepEqual(page.lens(), [false, true]);
    page.ui.update(createDemoSnapshot());
    const exceptions = wire(page.root);
    assert.ok(exceptions.length > 0);
    assert.ok(exceptions.every(p => !p.classList.contains('wire-hidden')), 'the map draws the kept filters');
    // Back to today's choices, which are then kept as such.
    page.toggle();
    page.stream('exceptions').click();
    page.stream('data').click();
    page.button('Load').click();
  });
  start(storage, {}, page => {
    assert.equal(page.view(), 'table', 'the kept view goes before `overview`');
    assert.deepEqual(page.streams(), DEFAULT_STREAMS);
    assert.deepEqual(page.lens(), [true, false]);
  });
});

test('a view change the page makes itself is not kept', () => {
  for (const entries of [{}, { [VIEW]: 'table' }]) {
    const storage = memory(entries);
    start(storage, { overview: true }, page => {
      page.ui.update(createDemoSnapshot());
      page.ui.select('alpha.rcv');
      const zoom = page.root.querySelector('.obs-panel').querySelectorAll('button')
        .find(b => b.textContent.startsWith('Zoom Inside'));
      zoom.click();
      assert.equal(page.view(), 'map');
      assert.equal(storage.map.get(VIEW), entries[VIEW]);
    });
  }
});

test('Paused is not kept', () => {
  const storage = memory();
  start(storage, {}, page => {
    page.button('\u25c9 Live').click();
    assert.equal(page.live(), false);
    assert.equal(storage.map.size, 0);
  });
  start(storage, {}, page => assert.equal(page.live(), true));
});

test('unknown or broken stored values give the defaults', () => {
  for (const damaged of ['', 'null', 'true', '7', '"data"', '[]', '[false,false]', '{', 'Map', 'PURE',
    '{"data":"false","exceptions":1,"other":true}']) {
    for (const overview of [true, false]) {
      start(memory({ [VIEW]: damaged, [STREAMS]: damaged, [LENS]: damaged }), { overview }, page => {
        assert.equal(page.view(), overview ? 'table' : 'map', damaged);
        assert.deepEqual(page.streams(), DEFAULT_STREAMS, damaged);
        assert.deepEqual(page.lens(), [true, false], damaged);
      });
    }
  }
});

test('a page that may keep nothing still works', () => {
  const refuse = () => { throw new Error('denied'); };
  start({ getItem: refuse, setItem: refuse }, {}, page => {
    page.toggle();
    page.stream('exceptions').click();
    page.button('Pure').click();
    assert.equal(page.view(), 'table');
    assert.equal(page.streams().exceptions, true);
    assert.deepEqual(page.lens(), [false, true]);
  });
});

const ACTIVE = 'coglet-console-active';
// `busy` reports no numbers and runs, so it is not called idle; `quiet` is.
const idleAndBusy = {
  scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'idle', children: [
    { id: 'busy', label: 'busy', kind: 'coglet', status: 'running' },
    { id: 'quiet', label: 'quiet', kind: 'coglet', status: 'idle' },
  ] },
};

/** A new start in the table; `act` also gets what 'Active only' shows. */
function startTable(storage, act) {
  start(storage, { overview: true }, page => {
    page.ui.update(idleAndBusy);
    const names = () => page.root.querySelectorAll('.tp-name').map(n => n.textContent);
    act({
      ...page,
      active: () => page.button('Active only').getAttribute('aria-pressed'),
      quiet: () => names().includes('quiet'),
      press: key => page.root.querySelector('.tp-grid').dispatchEvent(new StubEvent('keydown', { key })),
    });
  });
}

test("'Active only' is kept for the next start", () => {
  const storage = memory();
  startTable(storage, page => {
    assert.equal(page.active(), 'false');
    assert.equal(page.quiet(), true);
    assert.equal(storage.map.size, 0, 'the default is not a choice');
    page.button('Active only').click();
    assert.equal(storage.map.get(ACTIVE), 'on');
  });
  startTable(storage, page => {
    assert.equal(page.active(), 'true');
    assert.equal(page.quiet(), false, 'the new table leaves out what is idle');
    page.press('i');
    assert.equal(storage.map.get(ACTIVE), 'off');
  });
  startTable(storage, page => {
    assert.equal(page.active(), 'false');
    assert.equal(page.quiet(), true);
  });
});

test("showing a hidden row does not change the kept 'Active only'", () => {
  const storage = memory({ [ACTIVE]: 'on' });
  startTable(storage, page => {
    assert.equal(page.ui.select('quiet'), true);
    assert.equal(page.active(), 'false');
    assert.equal(page.quiet(), true);
    assert.equal(storage.map.get(ACTIVE), 'on');
  });
  startTable(storage, page => {
    assert.equal(page.active(), 'true');
    assert.equal(page.quiet(), false);
  });
});

test("a damaged 'Active only' is off", () => {
  for (const damaged of ['', 'off', 'true', 'ON', '1', 'null', '"on"']) {
    startTable(memory({ [ACTIVE]: damaged }), page => {
      assert.equal(page.active(), 'false', damaged);
      assert.equal(page.quiet(), true, damaged);
    });
  }
});

// ------------------------------------------------- the table with no row to show

const quietOnly = {
  scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'idle', children: [
    { id: 'quiet', label: 'quiet', kind: 'coglet', status: 'idle' },
  ] },
};

/** What an empty table shows and offers, and ways to narrow it. */
function emptyTable(page) {
  const table = page.root.querySelector('.obs-table');
  const empty = table.querySelector('.tp-empty'), filter = page.root.querySelector('.tp-filter');
  const grid = table.querySelector('.tp-grid');
  let focused = 0;
  grid.focus = () => { focused++; };
  return {
    message: () => (empty.hidden ? null : empty.querySelector('p').textContent),
    offer: () => { const b = empty.querySelector('button'); return empty.hidden || b.hidden ? null : b; },
    type: (text) => { filter.value = text; filter.dispatchEvent(new StubEvent('input')); },
    state: group => table.querySelector('.tp-chips').querySelector(`[data-group="${group}"]`),
    names: () => table.querySelectorAll('.tp-name').map(n => n.textContent),
    filter, focused: () => focused,
  };
}

test('an empty table names what hides the rows', () => {
  start(memory(), { overview: true }, page => {
    const table = emptyTable(page);
    page.ui.update(quietOnly);
    assert.equal(table.message(), null);

    page.button('Active only').click();
    assert.equal(table.message(), "No row to show with 'Active only'.");
    assert.equal(table.offer().textContent, 'Show all');
    page.button('Active only').click();

    table.type('  zzz ');
    assert.equal(table.message(), 'No row to show with the text “zzz”.');
    page.button('Active only').click();
    assert.equal(table.message(), "No row to show with 'Active only' and the text “zzz”.");
    table.state('idle').click();
    assert.equal(table.message(), "No row to show with 'Active only', the state “idle” and the text “zzz”.");
    table.type('');
    assert.equal(table.message(), "No row to show with 'Active only' and the state “idle”.");
    page.button('Active only').click();
    assert.equal(table.message(), null);

    // The chosen state stays when its last row leaves it.
    page.ui.update(idleAndBusy);
    table.state('running').click();
    page.ui.update(quietOnly);
    assert.equal(table.message(), 'No row to show with the state “running”.');
    assert.ok(table.offer());
  });
});

test("'Show all' brings the rows back and keeps 'Active only' off", () => {
  const storage = memory({ [ACTIVE]: 'on' });
  start(storage, { overview: true }, page => {
    const table = emptyTable(page);
    page.ui.update(quietOnly);
    table.state('idle').click();
    table.type('zzz');
    table.offer().click();
    assert.deepEqual(table.names(), ['root', 'quiet']);
    assert.equal(table.message(), null);
    assert.equal(table.filter.value, '');
    assert.equal(table.state('idle').getAttribute('aria-pressed'), 'false');
    assert.equal(page.button('Active only').getAttribute('aria-pressed'), 'false');
    assert.equal(storage.map.get(ACTIVE), 'off');
    assert.equal(table.focused(), 1, 'the focus goes to the table');
  });
  start(storage, { overview: true }, page => {
    page.ui.update(quietOnly);
    assert.equal(page.button('Active only').getAttribute('aria-pressed'), 'false');
    assert.deepEqual(emptyTable(page).names(), ['root', 'quiet']);
  });
});

test("the focus goes to the table when new data takes 'Show all' away", () => {
  start(memory({ [ACTIVE]: 'on' }), { overview: true }, page => {
    const table = emptyTable(page);
    page.ui.update(quietOnly);
    document.activeElement = table.offer();
    page.ui.update(quietOnly);
    assert.equal(table.focused(), 0, 'the button is still there');
    page.ui.update(idleAndBusy);
    assert.equal(table.message(), null);
    assert.equal(table.focused(), 1);
  });
});

test('a table with no data offers nothing to clear', () => {
  start(memory({ [ACTIVE]: 'on' }), { overview: true }, page => {
    const table = emptyTable(page);
    page.ui.update({ scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'idle', children: [] } });
    table.type('zzz');
    assert.equal(table.message(), 'Nothing is here yet.');
    assert.equal(table.offer(), null);
  });
});

test('a single coglet that is hidden is data, not an empty table', () => {
  start(memory({ [ACTIVE]: 'on' }), { overview: true }, page => {
    const table = emptyTable(page);
    page.ui.update({ scope: 's', root: { id: 'quiet', label: 'quiet', kind: 'coglet', status: 'idle' } });
    assert.equal(table.message(), "No row to show with 'Active only'.");
  });
});
