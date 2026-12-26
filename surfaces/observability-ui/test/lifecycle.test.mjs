import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot } from '../demo-fixture.mjs';
import { normalizeSnapshot } from '../model.mjs';

// ---------------------------------------------------------------------------
// Minimal DOM stub: just enough surface for index/canvas/panel/table.mjs to
// construct, update, and tear down under `node --test` (no browser, no jsdom).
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
    else if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = s;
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

// Import after the stub is installed lazily per-test; modules only touch the
// DOM globals inside createObservabilityUI(), so a static import is safe.
const { createObservabilityUI } = await import('../index.mjs');

function mount(options) {
  const env = installDom();
  const ui = createObservabilityUI(env.container, options);
  const rootEl = env.container.children[0];
  return { ...env, ui, rootEl };
}

const banner = (rootEl) => rootEl.querySelector('.obs-error-banner');
const statusText = (rootEl) => rootEl.querySelector('.obs-statusbar').children[1].textContent;

test('invalid snapshot shows an alert banner and the next valid snapshot recovers', () => {
  const env = mount();
  try {
    const { ui, rootEl } = env;
    assert.equal(banner(rootEl), null);

    ui.update({ scope: '   ', root: null });
    const b = banner(rootEl);
    assert.ok(b, 'error banner should be rendered');
    assert.equal(b.getAttribute('role'), 'alert');
    assert.match(b.textContent, /^Invalid snapshot: /);
    assert.equal(statusText(rootEl), 'Invalid snapshot');

    // A second invalid snapshot reuses the single banner rather than stacking.
    ui.update(null);
    assert.equal(rootEl.querySelectorAll('.obs-error-banner').length, 1);

    ui.update(createDemoSnapshot());
    assert.equal(banner(rootEl), null, 'banner is removed after a valid snapshot');
    assert.equal(rootEl.querySelectorAll('.obs-error-banner').length, 0);
    assert.match(statusText(rootEl), /^Acme \u00b7 \d+ nodes \u00b7 \d+ wires$/);
    assert.equal(rootEl.querySelector('strong').textContent, 'ACME');
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

// The bar cuts the help with an ellipsis in a narrow window, so the title must carry the whole of it.
test('the full keyboard and mouse help of the current view can be reached after each switch', () => {
  const env = mount();
  try {
    const { rootEl } = env;
    const help = rootEl.querySelector('.obs-statusbar').children[0];
    const toggle = rootEl.querySelector('.obs-view-toggle');
    const views = { map: /^Scroll .* multi-select$/, table: /^↑ ↓: move .* r: reverse$/ };
    for (const [i, view] of ['map', 'table', 'map', 'table'].entries()) {
      if (i > 0) toggle.click();
      assert.equal(rootEl.classList.contains('table-view'), view === 'table');
      assert.match(help.title, views[view]);
      assert.equal(help.title, help.textContent);
    }
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('a scope change resets panel state; the same scope preserves it', () => {
  const env = mount();
  try {
    const { ui, rootEl } = env;
    ui.update(createDemoSnapshot('scope/one'));

    // Select a node so the panel opens, then open the I/O Contract drawer.
    rootEl.querySelector('[data-node-id="alpha.rcv"]').click();
    const panelEl = rootEl.querySelector('.obs-panel');
    assert.equal(panelEl.hidden, false, 'panel opens on selection');
    const io = panelEl.querySelector('.io-contract');
    assert.ok(io, 'I/O contract drawer is rendered');
    io.open = true;
    io.dispatchEvent(new StubEvent('toggle'));

    // Same scope: ioOpen survives the model refresh and the drawer re-renders open.
    ui.update(createDemoSnapshot('scope/one'));
    assert.equal(rootEl.querySelector('.obs-panel').querySelector('.io-contract').open, true,
      'same-scope update must not reset panel state');

    // New scope: panel.resetState() runs (ioOpen -> false) and selection is cleared.
    ui.update(createDemoSnapshot('scope/two'));
    assert.equal(rootEl.querySelector('.obs-panel').hidden, true, 'selection cleared on scope change');
    rootEl.querySelector('[data-node-id="alpha.rcv"]').click();
    assert.equal(rootEl.querySelector('.obs-panel').querySelector('.io-contract').open, false,
      'ioOpen was reset by the scope change');
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('dropAnswers takes old patches and memory answers off the page, also a paused one, and keeps the selection', async () => {
  let resolve;
  const env = mount({ onQueryMemories: () => new Promise(r => { resolve = r; }) });
  const snapshot = () => ({ scope: 's', root: { id: 'r', label: 'r', children: [{ id: 'a', label: 'a', telemetry: {
    patches: [{ id: 'patch-1', diff: 'old diff' }], memories: [],
  } }] } });
  try {
    const { ui, rootEl } = env;
    const panel = () => rootEl.querySelector('.obs-panel');
    const tabButton = name => panel().querySelectorAll('button').find(b => b.getAttribute('data-tab') === name);
    const tab = name => tabButton(name).click();
    const answer = async (id) => { resolve([{ id }]); await new Promise(r => setImmediate(r)); };
    ui.update(snapshot());
    ui.select('a');
    tab('memories');
    const submit = () => panel().querySelector('.memories-panel').querySelector('form').dispatchEvent(new StubEvent('submit'));
    submit();
    await answer('memory-1');
    assert.match(panel().textContent, /memory-1/);

    rootEl.querySelectorAll('button').find(b => b.textContent === '◉ Live').click();
    ui.dropAnswers();
    assert.equal(panel().hidden, false, 'still selected');
    assert.doesNotMatch(panel().textContent, /memory-1/);
    assert.match(panel().textContent, /No memories/);
    assert.equal(tabButton('patches').hidden, true, 'no patch history, no Patches tab');
    assert.doesNotMatch(panel().textContent, /patch-1/, 'the paused page holds no old patch');

    // A query under way when the answers are dropped is not shown.
    tab('memories');
    submit();
    ui.dropAnswers();
    await answer('memory-2');
    assert.doesNotMatch(panel().textContent, /memory-2/);

    // The same patches, sent again, are drawn again.
    rootEl.querySelectorAll('button').find(b => b.textContent === '⏸ Paused').click();
    ui.update(snapshot());
    tab('patches');
    ui.dropAnswers();
    assert.equal(tabButton('patches').hidden, true);
    assert.equal(tabButton('overview').getAttribute('aria-selected'), 'true', 'the chosen tab went: back to Overview');
    ui.update(snapshot());
    assert.equal(tabButton('patches').hidden, false);
    tab('patches');
    assert.match(panel().textContent, /patch-1/);
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('the host learns of each selection change once and can select a node itself', () => {
  const seen = [];
  const env = mount({ onSelectionChange: ids => seen.push(ids) });
  try {
    const { ui, rootEl } = env;
    assert.equal(ui.select('alpha.rcv'), false, 'nothing to select before the first snapshot');
    ui.update(createDemoSnapshot('scope/one'));
    assert.deepEqual(seen, [], 'an empty selection is no news');

    assert.equal(ui.select('alpha.rcv'), true);
    ui.update(createDemoSnapshot('scope/one'));
    assert.deepEqual(seen, [['alpha.rcv']], 'the same selection is reported once');
    assert.equal(rootEl.querySelector('.obs-panel').hidden, false);

    assert.equal(ui.select('no.such.node'), false);
    assert.deepEqual(seen, [['alpha.rcv']]);

    ui.update(createDemoSnapshot('scope/two'));
    assert.deepEqual(seen, [['alpha.rcv'], []], 'a new scope clears the selection');

    ui.select('alpha.rcv');
    ui.update({ scope: 'scope/two' });
    assert.deepEqual(seen.at(-1), [], 'so does an invalid snapshot');
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('an error in the host callback does not count as an invalid snapshot', (t) => {
  const logged = t.mock.method(console, 'error', () => {});
  const env = mount({ onSelectionChange() { throw new Error('host boom'); } });
  try {
    env.ui.update(createDemoSnapshot('scope/one'));
    assert.equal(env.ui.select('alpha.rcv'), true);
    env.ui.update(createDemoSnapshot('scope/two'));
    assert.equal(env.rootEl.querySelector('.obs-error-banner'), null);
    assert.equal(logged.mock.callCount(), 2);
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('the Table button swaps map and table; a hidden map draws nothing and catches up', () => {
  const env = mount();
  try {
    const { ui, rootEl } = env;
    ui.update(createDemoSnapshot());
    const btn = rootEl.querySelector('.obs-view-toggle'), table = rootEl.querySelector('.obs-table');
    const cards = () => rootEl.querySelectorAll('.node-box');
    assert.equal(btn.textContent, 'Table');
    assert.equal(table.hidden, true);
    assert.equal(table.querySelectorAll('.tp-name').length, 0, 'a hidden table has no rows');

    btn.click();
    assert.equal(btn.textContent, 'Map');
    assert.equal(table.hidden, false);
    assert.equal(rootEl.classList.contains('table-view'), true);
    assert.ok(table.querySelectorAll('.tp-name').length > 0);
    const before = cards()[0];
    const changed = createDemoSnapshot();
    changed.root.status = 'error';
    ui.update(changed);
    assert.equal(cards()[0], before, 'the map is not drawn again behind the table');
    assert.equal(ui.select('alpha.rcv'), true);

    btn.click();
    assert.equal(btn.textContent, 'Table');
    assert.notEqual(cards()[0], before);
    assert.match(cards()[0].getAttribute('aria-label'), /status error$/, 'the map caught up');
    assert.equal(cards().find(c => c.dataset.nodeId === 'alpha.rcv').classList.contains('is-selected'), true,
      'what was chosen in the table is chosen on the map');
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('with `overview` the console opens as a table, and a new scope drops the choice', () => {
  const chosen = [];
  const env = mount({ overview: true, onSelectionChange: ids => chosen.push(ids) });
  try {
    const { ui, rootEl } = env;
    ui.update(createDemoSnapshot('one'));
    assert.equal(rootEl.querySelector('.obs-table').hidden, false);
    assert.equal(rootEl.querySelectorAll('.node-box').length, 0);
    ui.select('alpha.rcv');
    ui.update(createDemoSnapshot('one'));
    ui.update(createDemoSnapshot('two'));
    assert.deepEqual(chosen, [['alpha.rcv'], []]);
    ui.update({});
    assert.equal(rootEl.querySelectorAll('.tp-name').length, 0);
  } finally {
    env.ui.destroy();
    env.restore();
  }
});

test('the table keeps the sort column and direction for the next start', () => {
  const storage = new Map();
  const before = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', {
    value: { getItem: k => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, String(v)) },
    configurable: true,
  });
  const coglet = (id, busySeconds) => ({ id, label: id, kind: 'coglet', status: 'running', stats: { at: 1000, steps: 1, busySeconds } });
  const snapshot = { scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'idle', children: [coglet('a', 2), coglet('b', 1)] } };
  /** A new start with what is in storage; `act` gets the table. */
  const start = (act) => {
    const env = mount({ overview: true });
    try {
      env.ui.update(snapshot);
      const table = env.rootEl.querySelector('.obs-table');
      const head = table.querySelector('.tp-head'), grid = table.querySelector('.tp-grid');
      act({
        sorted: () => head.children.filter(c => c.getAttribute('aria-sort') !== 'none')
          .map(c => `${c.children[0].dataset.sort} ${c.getAttribute('aria-sort')}`),
        click: key => head.dispatchEvent(new StubEvent('click', { target: head.querySelector(`[data-sort="${key}"]`) })),
        press: key => grid.dispatchEvent(new StubEvent('keydown', { key })),
        names: () => table.querySelectorAll('.tp-name').map(n => n.textContent),
      });
    } finally {
      env.ui.destroy();
      env.restore();
    }
  };
  const saved = () => storage.get('coglet-console-sort');
  try {
    start(({ sorted, click, press }) => {
      assert.deepEqual(sorted(), ['busy descending']);
      assert.equal(saved(), undefined, 'the default is not a choice');
      click('word');
      assert.equal(saved(), 'word up');
      press('r');
      assert.equal(saved(), 'word down');
      press('>');
      assert.equal(saved(), 'name up');
      press('<');
      assert.equal(saved(), 'word up');
      click('name');
      click('name');
      assert.equal(saved(), 'name down');
    });
    start(({ sorted, names }) => {
      assert.deepEqual(sorted(), ['name descending']);
      assert.deepEqual(names().slice(-2), ['b', 'a']);
    });
    for (const damaged of ['', 'name', 'gone up', 'name sideways', 'name up more', '{"sort":"name"}']) {
      storage.set('coglet-console-sort', damaged);
      start(({ sorted }) => assert.deepEqual(sorted(), ['busy descending'], `kept: ${damaged}`));
    }
  } finally {
    if (before) Object.defineProperty(globalThis, 'localStorage', before); else delete globalThis.localStorage;
  }
});

test('a connected peer opens alone on the map and in the table; + still adds it', () => {
  const seen = [];
  const env = mount({ onSelectionChange: ids => seen.push(ids) });
  const motion = Object.getOwnPropertyDescriptor(globalThis, 'matchMedia');
  // With reduced motion the camera is there at once.
  globalThis.matchMedia = () => ({ matches: true });
  try {
    const { ui, rootEl } = env;
    ui.update(createDemoSnapshot());
    const button = (name, id) => rootEl.querySelector('.obs-panel').querySelectorAll('button')
      .find(b => b.getAttribute(`data-${name}-peer`) === id);
    const open = id => button('open', id);
    const camera = () => rootEl.querySelectorAll('g').map(g => g.getAttribute('transform'))
      .find(t => t?.includes('scale('));

    ui.select('alpha.rcv');
    assert.equal(open('alpha.run').localName, 'button');
    assert.equal(open('alpha.run').getAttribute('type'), 'button');
    button('add', 'alpha.run').click();
    assert.deepEqual(seen.at(-1), ['alpha.rcv', 'alpha.run'], '+ adds the peer');

    // From a selection of two, only the peer stays.
    const before = camera();
    open('alpha.mgr').click();
    assert.deepEqual(seen.at(-1), ['alpha.mgr']);
    assert.notEqual(camera(), before, 'the camera moved to the peer');

    rootEl.querySelector('.obs-view-toggle').click();
    ui.select('alpha.rcv');
    open('alpha.run').click();
    assert.deepEqual(seen.at(-1), ['alpha.run']);
    const table = rootEl.querySelector('.obs-table');
    assert.equal(table.hidden, false, 'the table stays');
    const row = table.querySelector('[data-node-id="alpha.run"]');
    assert.equal(row.getAttribute('aria-selected'), 'true');
    const grid = table.querySelector('.tp-grid');
    assert.equal(grid.getAttribute('aria-activedescendant'), row.id || row.getAttribute('id'), 'the row is revealed');
    button('add', 'alpha.rcv').click();
    assert.deepEqual(seen.at(-1), ['alpha.run', 'alpha.rcv'], '+ adds in the table too');
  } finally {
    if (motion) Object.defineProperty(globalThis, 'matchMedia', motion); else delete globalThis.matchMedia;
    env.ui.destroy();
    env.restore();
  }
});

test('a jump from Find, a peer or \'Failed inside\' keeps the surroundings in view; Zoom Inside goes closer', () => {
  const env = mount();
  const motion = Object.getOwnPropertyDescriptor(globalThis, 'matchMedia');
  // With reduced motion the camera is there at once.
  globalThis.matchMedia = () => ({ matches: true });
  try {
    const { ui, rootEl } = env;
    const PLAIN = 'alpha.run', PART = 'alpha.wd'; // PART is inside a compact card
    const snapshot = createDemoSnapshot();
    const fail = (node) => {
      if (node.id === PLAIN || node.id === PART) node.status = 'error';
      node.children?.forEach(fail);
    };
    fail(snapshot.root);
    snapshot.edges.push({ id: 'to-part', source: 'alpha.rcv', target: PART, stream: 'data' });
    ui.update(snapshot);
    const { nodes } = normalizeSnapshot(snapshot);

    const panel = () => rootEl.querySelector('.obs-panel');
    const card = id => rootEl.querySelectorAll('.node-box').find(c => c.dataset.nodeId === id);
    const zoom = () => Number(rootEl.querySelectorAll('g')
      .map(g => g.getAttribute('transform')).find(t => t?.includes('scale(')).match(/scale\((.+)\)/)[1]);
    const drawn = (id) => {
      for (let n = card(id); n; n = n.parentNode) if (n.style?.display === 'none') return false;
      return true;
    };
    const jumps = {
      Find(id) {
        rootEl.querySelector('.obs-find').click();
        const input = rootEl.querySelector('.obs-search-input');
        const { address } = nodes.get(id);
        input.value = address;
        input.dispatchEvent(new StubEvent('input'));
        rootEl.querySelector('.obs-search').querySelectorAll('button')
          .find(b => b.children[1].textContent === address).click();
      },
      'a connected peer'(id) {
        ui.select('alpha.rcv');
        panel().querySelectorAll('button').find(b => b.getAttribute('data-open-peer') === id).click();
      },
      'Failed inside'(id) {
        ui.select('alpha');
        panel().querySelector(`[data-focus="failed:${id}"]`).click();
      },
    };
    for (const [name, jump] of Object.entries(jumps)) {
      for (const [id, most] of [[PLAIN, 1.5], [PART, 2.25]]) {
        ui.fit(false);
        jump(id);
        assert.equal(card(id).classList.contains('is-selected'), true, `${name} selects ${id}`);
        assert.equal(zoom(), most, `${name} to ${id}`);
        assert.equal(drawn(id), true, `${name} draws ${id}`);
      }
    }

    // A large group is still fitted whole, further out than the maximum.
    jumps.Find('alpha');
    assert.ok(zoom() < 1.5, `${zoom()}`);

    ui.select(PLAIN);
    panel().querySelectorAll('button').find(b => b.textContent.startsWith('Zoom Inside')).click();
    assert.ok(zoom() > 1.5, `Zoom Inside: ${zoom()}`);
  } finally {
    if (motion) Object.defineProperty(globalThis, 'matchMedia', motion); else delete globalThis.matchMedia;
    env.ui.destroy();
    env.restore();
  }
});

test("'Up to' moves the map so that the parent is in view", () => {
  const env = mount();
  const motion = Object.getOwnPropertyDescriptor(globalThis, 'matchMedia');
  // With reduced motion the camera is there at once.
  globalThis.matchMedia = () => ({ matches: true });
  try {
    const { ui, rootEl, win } = env;
    ui.update(createDemoSnapshot());
    const { nodes } = normalizeSnapshot(createDemoSnapshot());
    const camera = () => rootEl.querySelectorAll('g').map(g => g.getAttribute('transform'))
      .find(t => t?.includes('scale(')).match(/-?[\d.]+/g).map(Number);
    /** Whole, and left of the details, which are 420 wide. */
    const inView = (id) => {
      const [x, y, z] = camera(), n = nodes.get(id);
      const left = x + n.x * z, top = y + n.y * z;
      return left >= -1 && top >= -1 && left + n.w * z <= 1200 - 420 + 1 && top + n.h * z <= 800 + 1;
    };
    ui.select('alpha.rcv');
    for (let i = 0; i < 40; i++) win.fire('keydown', new StubEvent('keydown', { key: 'ArrowLeft', target: new StubElement('div') }));
    assert.equal(inView('alpha.pipe'), false, 'the parent is off screen');
    rootEl.querySelector('.obs-panel').querySelector('[data-focus="up"]').click();
    assert.equal(rootEl.querySelector('[data-node-id="alpha.pipe"]').classList.contains('is-selected'), true);
    assert.equal(inView('alpha.pipe'), true, `camera ${camera()}`);
  } finally {
    if (motion) Object.defineProperty(globalThis, 'matchMedia', motion); else delete globalThis.matchMedia;
    env.ui.destroy();
    env.restore();
  }
});

test('destroy() removes the window keydown listener and the root element', () => {
  const env = mount();
  try {
    const { ui, rootEl, win, container } = env;
    ui.update(createDemoSnapshot());
    assert.equal(win.listenerCount('keydown'), 1);
    assert.equal(container.children[0], rootEl);

    // While mounted, Escape reaches the handler (it preventDefaults '/' and 'f').
    const live = new StubEvent('keydown', { key: 'f', target: new StubElement('div') });
    win.fire('keydown', live);
    assert.equal(live.defaultPrevented, true, 'keydown handler is live before destroy');

    ui.destroy();
    assert.equal(win.listenerCount('keydown'), 0, 'keydown listener removed');
    assert.equal(rootEl.parentNode, null, 'root element detached from container');
    assert.equal(container.children.length, 0);

    const after = new StubEvent('keydown', { key: 'f', target: new StubElement('div') });
    win.fire('keydown', after);
    assert.equal(after.defaultPrevented, false, 'no handler runs after destroy');
    // The canvas resize/scroll listeners are released as well.
    assert.equal(win.listenerCount('resize'), 0);
    assert.equal(win.listenerCount('scroll'), 0);
  } finally {
    env.restore();
  }
});
