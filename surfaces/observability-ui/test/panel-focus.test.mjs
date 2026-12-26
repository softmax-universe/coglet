import assert from 'node:assert/strict';
import test from 'node:test';

// Keyboard focus across redraws of the details panel, and aria-pressed on its filters. Unlike the other
// stubs, this one behaves like a browser in what matters here: an element that leaves the page loses the
// focus, and putting it back does not return it.

let focused = null;
const within = (node, root) => {
  while (node && node !== root) node = node.parentNode;
  return node === root;
};
/** Takes a node off its parent; the focus on it or inside it is gone with that. */
function detach(node) {
  if (!node.parentNode) return;
  if (focused && within(focused, node)) focused = null;
  node.parentNode.children = node.parentNode.children.filter(c => c !== node);
  node.parentNode = null;
}

class StubNode {
  constructor(tag) {
    Object.assign(this, {
      localName: String(tag), children: [], parentNode: null, attrs: new Map(), listeners: new Map(), _text: '',
      hidden: false, disabled: false, value: '', open: false, className: '', style: {}, dataset: {}, tabIndex: 0,
    });
    const names = () => new Set(this.className.split(/\s+/).filter(Boolean));
    this.classList = {
      toggle: (name, force) => {
        const set = names();
        if (force ?? !set.has(name)) set.add(name); else set.delete(name);
        this.className = [...set].join(' ');
      },
      contains: name => names().has(name),
    };
  }
  setAttribute(k, v) {
    this.attrs.set(k, String(v));
    if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-(\w)/g, (_, c) => c.toUpperCase())] = String(v);
    if (k === 'class') this.className = String(v);
  }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  set textContent(t) { this.replaceChildren(); this._text = String(t); }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) {
    for (const it of items) {
      const node = typeof it === 'string' ? text(it) : it;
      detach(node);
      node.parentNode = this;
      this.children.push(node);
    }
  }
  replaceChildren(...items) { [...this.children].forEach(detach); this._text = ''; this.append(...items); }
  replaceWith(node) {
    const parent = this.parentNode, at = parent.children.indexOf(this);
    detach(this);
    node.parentNode = parent;
    parent.children.splice(at, 0, node);
  }
  remove() { detach(this); }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) || []), fn]); }
  click() { for (const fn of this.listeners.get('click') || []) fn({ target: this, preventDefault() {} }); }
  focus() { if (!this.disabled) focused = this; }
  getRootNode() { return { activeElement: focused }; }
  *walk() {
    yield this;
    for (const c of this.children) if (c.walk) yield* c.walk();
  }
  querySelectorAll(sel) {
    const attr = /^(\w*)\[([\w-]+)\]$/.exec(sel);
    const match = n => (attr ? (!attr[1] || n.localName === attr[1]) && n.attrs.has(attr[2])
      : sel.startsWith('.') ? n.classList.contains(sel.slice(1)) : n.localName === sel);
    return [...this.walk()].filter(n => n !== this && match(n));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}
const text = t => ({ textContent: String(t), parentNode: null });

globalThis.document = {
  createElement: tag => new StubNode(tag),
  createElementNS: (ns, tag) => new StubNode(tag),
  createTextNode: text,
};

const { createPanel } = await import('../panel.mjs');

// ---- A node with every control of the panel ----------------------------------

const node = (id, over = {}) => ({
  id, address: `root.${id}`, label: id.toUpperCase(), description: 'd', kind: 'coglet', status: 'ok',
  sessions: [], parentId: null, ioContract: null,
  telemetry: { metrics: [], events: [], logs: [], patches: [], memories: [] },
  ...over,
});
const series = key => ({ key, label: key, shortLabel: key.toUpperCase(), unit: '', color: '#abcdef', windows: { '1h': [{ t: 't', v: 1 }, { t: 'u', v: 2 }] } });
const telemetry = () => ({
  metrics: [series('a'), series('b')],
  events: [{ kind: 'signal', type: 'tick', ts: 't', ageMin: 30, summary: '', payload: '' }],
  logs: [{ level: 'WARN', source: 's', msg: 'm', fields: '', ts: 't' }],
  patches: [{ id: 'p1', ts: 't', summary: 'fix', author: '', status: '', diff: 'd' }],
  memories: [],
});

function setup() {
  focused = null;
  const nodes = new Map([
    ['top', node('top')],
    ['one', node('one', { parentId: 'top', sessions: [{ id: 's1' }], telemetry: telemetry() })],
    ['bad', node('bad', { parentId: 'one', status: 'error' })],
    ['peer', node('peer')],
  ]);
  const model = {
    scope: 'test', nodes, childrenMap: new Map([['one', ['bad']]]), edges: [{ source: 'one', target: 'peer' }],
  };
  const root = new StubNode('div');
  root.id = 'root';
  const h = { root, model, selected: ['one'] };
  h.show = () => h.panel.render(model, new Set(h.selected));
  const select = (...ids) => { h.selected = ids; h.show(); };
  h.panel = createPanel(root, {
    onClearSelection() {},
    // As a host does that draws again at once, with something new.
    onZoomToNode: () => h.change(),
    onSelectSingle: id => select(id),
    onFocusAndSelect: id => select(id),
    onToggleMulti: id => select(...(h.selected.includes(id) ? h.selected.filter(s => s !== id) : [...h.selected, id])),
  }, {
    onJoinSession() {},
    onViewAction() {},
    cogletViews: { x: { inspectorSections: () => [{ type: 'action', id: 'run', label: 'Run' }] } },
  });
  nodes.get('one').cogletType = 'x';
  h.show();
  /** An update that changes the selected node. */
  let changes = 0;
  h.change = (over = {}) => {
    for (const id of h.selected) nodes.set(id, { ...nodes.get(id), description: `changed ${++changes}`, ...over });
    h.show();
  };
  h.find = key => root.querySelectorAll('[data-focus]').find(n => n.getAttribute('data-focus') === key) ?? null;
  h.button = label => root.querySelectorAll('button').find(b => b.textContent === label);
  h.tab = name => root.querySelectorAll('button').find(b => b.dataset.tab === name);
  return h;
}
/** The new control named `key` has the focus, and it is not the element that had it. */
function assertMoved(h, before, key) {
  const next = h.find(key);
  assert.ok(next, `${key} is there`);
  assert.notEqual(next, before, `${key} is a new element`);
  assert.equal(focused, next, `${key} has the focus`);
}
/** Every button with a state tells it, and tells what its class draws. */
function pressed(h) {
  const filters = h.root.querySelectorAll('button').filter(b => b.attrs.has('aria-pressed'));
  for (const b of filters) assert.equal(b.getAttribute('aria-pressed'), String(b.classList.contains('active')), b.textContent);
  return filters.filter(b => b.getAttribute('aria-pressed') === 'true').map(b => b.textContent);
}

// ---- Focus -------------------------------------------------------------------

test('focus: a press on an Events filter leaves the focus on the new pill', () => {
  const h = setup();
  for (const key of ['events:signal', 'events:exception', 'events:patch', 'events:all']) {
    const before = h.find(key);
    before.focus();
    before.click();
    assertMoved(h, before, key);
    assert.equal(focused.getAttribute('aria-pressed'), 'true');
  }
});

test('focus: a press on a metric series button, or on Zoom Inside, leaves the focus on the new one', () => {
  const h = setup();
  h.button('Graph').focus();
  h.button('Graph').click();
  assert.equal(focused, h.button('Graph'), 'the toolbar is not made anew');
  for (const key of ['series:b', 'series:a', 'zoom']) {
    const before = h.find(key);
    before.focus();
    before.click();
    assertMoved(h, before, key);
  }
});

test('focus: a changing update of the same selection keeps the focus on each control', () => {
  const h = setup();
  h.button('Graph').click();
  for (const key of ['zoom', 'up', 'join:s1', 'failed:bad', 'io', 'action:run', 'events:all', 'series:b', 'warn', 'open:peer', 'add:peer']) {
    const before = h.find(key);
    assert.ok(before, key);
    before.focus();
    h.change();
    assertMoved(h, before, key);
  }
});

test('focus: with several nodes selected, the remove and peer buttons keep it', () => {
  const h = setup();
  h.selected = ['one', 'top'];
  h.show();
  for (const key of ['remove:one', 'remove:top', 'open:peer', 'add:peer']) {
    const before = h.find(key);
    before.focus();
    h.change();
    assertMoved(h, before, key);
  }
});

test('focus: an update of a selected node’s state or reason keeps it on a remove button', () => {
  const h = setup();
  h.selected = ['one', 'top'];
  h.show();
  for (const over of [{ status: 'error' }, { note: 'exit 1' }]) {
    const before = h.find('remove:top');
    before.focus();
    h.model.nodes.set('one', { ...h.model.nodes.get('one'), ...over });
    h.show();
    assertMoved(h, before, 'remove:top');
  }
  assert.ok(h.root.querySelector('.multi-pill-list').textContent.includes('Status: errorexit 1'));
});

test('focus: the logs edge and a patch keep it too', () => {
  const h = setup();
  const edge = h.root.querySelector('.obs-edge-y');
  edge.focus();
  h.change();
  assert.equal(focused, edge);
  h.tab('patches').click();
  const before = h.root.querySelector('.patches-panel').querySelector('summary');
  before.focus();
  h.change();
  assertMoved(h, before, before.getAttribute('data-focus'));
});

test('focus: nothing takes it if the control is gone', () => {
  const h = setup();
  h.find('failed:bad').focus();
  h.model.childrenMap.set('one', []);
  h.change();
  assert.equal(focused, null);
  h.find('open:peer').focus();
  h.model.edges = [];
  h.change();
  assert.equal(focused, null);
  h.find('events:all').focus();
  h.change({ telemetry: { ...telemetry(), events: [] } });
  assert.equal(focused, null);
});

test('focus: nothing takes it if the selection changed', () => {
  for (const key of ['up', 'failed:bad', 'open:peer', 'add:peer']) {
    const h = setup();
    const before = h.find(key);
    before.focus();
    before.click();
    assert.notDeepEqual(h.selected, ['one'], key);
    assert.equal(focused, null, key);
  }
  // Both nodes have a Zoom Inside; it is another node's.
  const h = setup();
  h.find('zoom').focus();
  h.selected = ['peer'];
  h.show();
  assert.ok(h.find('zoom'));
  assert.equal(focused, null);
});

test('focus: an update does not bring it into the panel from outside', () => {
  const h = setup(), outside = new StubNode('button');
  outside.setAttribute('data-focus', 'zoom');
  outside.focus();
  h.change();
  assert.equal(focused, outside);
});

// ---- Scroll position ---------------------------------------------------------

test('scroll: another selection or scope starts at the top', () => {
  const h = setup(), body = h.root.querySelector('.sp-body');
  const fromEnd = (what, change) => {
    body.scrollTop = 1080;
    change();
    assert.equal(body.scrollTop, 0, what);
  };
  fromEnd('a peer', () => h.find('open:peer').click());
  fromEnd('several nodes', () => { h.selected = ['peer', 'one']; h.show(); });
  fromEnd('a selection after none', () => { h.selected = []; h.show(); h.selected = ['one']; h.show(); });
  fromEnd('another scope', () => { h.model.scope = 'other'; h.show(); });
  fromEnd('a node that comes later', () => {
    h.selected = ['late'];
    h.show();
    h.model.nodes.set('late', node('late'));
    h.show();
  });
});

test('scroll: the same selection keeps its place', () => {
  const h = setup(), body = h.root.querySelector('.sp-body');
  const stays = (what, change) => {
    body.scrollTop = 120;
    change();
    assert.equal(body.scrollTop, 120, what);
  };
  stays('a changed node', () => h.change());
  stays('the same model', () => h.show());
  stays('a filter', () => h.find('events:signal').click());
  stays('a time range', () => h.panel.setTimeRange('6h'));
});

// ---- aria-pressed ------------------------------------------------------------

test('aria-pressed: filters, views, ranges, series and WARN only tell what their class draws', () => {
  const h = setup();
  assert.deepEqual(pressed(h), ['Sparklines', '1h', 'All']);
  h.button('6h').click();
  h.find('events:signal').click();
  h.button('WARN only').click();
  assert.deepEqual(pressed(h), ['Sparklines', '6h', 'Signals', 'WARN only']);
  h.button('Graph').click();
  h.find('series:b').click();
  assert.deepEqual(pressed(h), ['Graph', '6h', 'B', 'Signals', 'WARN only']);
  h.change();
  assert.deepEqual(pressed(h), ['Graph', '6h', 'B', 'Signals', 'WARN only']);
  h.button('WARN only').click();
  h.panel.setTimeRange('5m');
  h.button('Sparklines').click();
  assert.deepEqual(pressed(h), ['Sparklines', '5m', 'Signals']);
  // A sparkline card opens the graph.
  h.root.querySelector('.metric-card').click();
  assert.deepEqual(pressed(h), ['Graph', '5m', 'A', 'Signals']);
  // Each of the others says that it is not pressed.
  for (const label of ['Sparklines', '1h', '24h', 'B', 'All', 'Patches', 'WARN only']) {
    const off = h.root.querySelectorAll('button').find(b => b.textContent === label && b.attrs.has('aria-pressed'));
    assert.equal(off.getAttribute('aria-pressed'), 'false', label);
  }
});
