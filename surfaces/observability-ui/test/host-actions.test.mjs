import assert from 'node:assert/strict';
import test from 'node:test';

// Host-interaction tests for panel.mjs (Send Event / Join Session). Test-only:
// the DOM stub below is a copy of the minimal stub in panel.test.mjs, with the
// textarea value seeded from its text and `id` reflected from its attribute
// (as a real DOM does). Playwright's test_host_hooks.py covers the same paths in a browser
// but is not part of required CI.

class StubNode {
  constructor(tag, ns = null) {
    this.tagName = String(tag).toUpperCase();
    this.localName = String(tag);
    this.namespaceURI = ns;
    this.children = [];
    this.parentNode = null;
    this.attrs = new Map();
    this.listeners = new Map();
    this._text = '';
    this.hidden = false;
    this.disabled = false;
    this.value = '';
    this.open = false;
    this.className = '';
    this.style = {};
    this.dataset = {};
    this.tabIndex = 0;
    const self = this;
    this.classList = {
      toggle(name, force) {
        const set = new Set(self.className.split(/\s+/).filter(Boolean));
        const on = force === undefined ? !set.has(name) : !!force;
        if (on) set.add(name); else set.delete(name);
        self.className = [...set].join(' ');
      },
      contains: name => self.className.split(/\s+/).includes(name),
    };
  }
  setAttribute(k, v) {
    const s = String(v);
    this.attrs.set(k, s);
    if (k.startsWith('data-')) this.dataset[k.slice(5).replace(/-(\w)/g, (_, c) => c.toUpperCase())] = s;
    if (k === 'value') this.value = s;
    if (k === 'id') this.id = s;
    if (k === 'class') this.className = s;
  }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  set textContent(t) { this.children = []; this._text = String(t); if (this.localName === 'textarea') this.value = this._text; }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) {
    for (const it of items) {
      const node = typeof it === 'string' ? new StubText(it) : it;
      node.parentNode = this;
      this.children.push(node);
    }
  }
  appendChild(n) { this.append(n); return n; }
  replaceChildren(...items) { this.children = []; this._text = ''; this.append(...items); }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter(c => c !== this);
    this.parentNode = null;
  }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatch(type, event = {}) {
    const e = { type, target: this, preventDefault() {}, ...event };
    for (const fn of this.listeners.get(type) || []) fn(e);
  }
  click() { this.dispatch('click'); }
  focus() { this.focused = true; }
  *walk() {
    yield this;
    for (const c of this.children) if (c instanceof StubNode) yield* c.walk();
  }
  querySelector(sel) {
    for (const n of this.walk()) if (n !== this && matches(n, sel)) return n;
    return null;
  }
  querySelectorAll(sel) { return [...this.walk()].filter(n => n !== this && matches(n, sel)); }
  getBoundingClientRect() { return { left: 0, width: 100, top: 0, height: 100 }; }
}
class StubText {
  constructor(t) { this._text = String(t); this.parentNode = null; }
  get textContent() { return this._text; }
}
function matches(n, sel) {
  if (sel.startsWith('.')) return n.className.split(/\s+/).includes(sel.slice(1));
  return n.localName === sel;
}
class StubDialog extends StubNode {
  showModal() { this.open = true; this.showCount = (this.showCount || 0) + 1; }
  close() { this.open = false; this.closeCount = (this.closeCount || 0) + 1; }
}

globalThis.document = {
  createElement: tag => (tag === 'dialog' ? new StubDialog(tag) : new StubNode(tag)),
  createElementNS: (ns, tag) => new StubNode(tag, ns),
  createTextNode: t => new StubText(t),
};

const { createPanel } = await import('../panel.mjs');

// ---- Helpers ----------------------------------------------------------------

const EMPTY_TELEMETRY = { metrics: [], events: [], logs: [], patches: [], memories: [] };
function makeNode(over = {}) {
  return {
    id: 'n1', address: 'root.coglet1', label: 'Coglet 1', description: 'desc',
    kind: 'coglet', status: 'ok', sessions: [], parentId: null,
    telemetry: EMPTY_TELEMETRY, ioContract: null,
    ...over,
  };
}
const contract = (...names) => ({ requests: names.map(name => ({ name })), responses: [], alarms: [] });

function mount(node, options) {
  const root = new StubNode('div');
  root.id = 'root';
  const callbacks = { onClearSelection() {}, onZoomToNode() {}, onSelectSingle() {}, onToggleMulti() {}, onFocusAndSelect() {} };
  const panel = createPanel(root, callbacks, options);
  const model = { scope: 'test', nodes: new Map([[node.id, node]]), edges: [] };
  panel.render(model, new Set([node.id]));
  const actions = root.querySelector('.sp-actions');
  const drawer = root.querySelector('.send-event');
  const form = drawer?.querySelector('form') ?? null;
  const h = { root, panel, actions, drawer, form };
  if (form) {
    h.type = form.children.find(c => c.localName === 'select' || c.localName === 'input');
    h.payload = form.querySelector('textarea');
    h.send = form.querySelector('button');
    h.status = form.children.find(c => c.getAttribute('role') === 'status');
  }
  return h;
}
const submit = h => h.form.dispatch('submit');
const tick = () => new Promise(resolve => setImmediate(resolve));
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
};
const joinButtons = h => h.actions.querySelectorAll('button').filter(b => b.textContent.startsWith('Join Session'));
const joinStatuses = h => h.actions.children.filter(c => c.getAttribute?.('role') === 'status');

// ---- (1) Feature gating -------------------------------------------------------

test('without host handlers no Send Event drawer and no Join buttons render', () => {
  const h = mount(makeNode({ sessions: [{ id: 's1', model: 'm', state: 'run', tokPerMin: 1, startedAt: 't' }], ioContract: contract('ping') }), {});
  assert.equal(h.drawer, null);
  assert.equal(joinButtons(h).length, 0);
  // Non-function handlers are treated as absent.
  const h2 = mount(makeNode({ sessions: [{ id: 's1' }] }), { onSendEvent: 'nope', onJoinSession: {} });
  assert.equal(h2.drawer, null);
  assert.equal(joinButtons(h2).length, 0);
});

// ---- (2) Send Event controls ----------------------------------------------------

test('Send Event renders a <select> with de-duplicated request names', () => {
  const h = mount(makeNode({ ioContract: contract('ping', 'pong', 'ping') }), { onSendEvent() {} });
  assert.ok(h.drawer);
  assert.equal(h.type.localName, 'select');
  assert.deepEqual(h.type.children.map(o => o.getAttribute('value')), ['ping', 'pong']);
  assert.deepEqual(h.type.children.map(o => o.textContent), ['ping', 'pong']);
  assert.equal(h.type.disabled, false);
  assert.equal(h.payload.disabled, false);
  assert.equal(h.send.disabled, false);
  assert.equal(h.status.textContent, '');
});

test('Send Event with no declared requests and no freeform is disabled with a status message', () => {
  for (const node of [makeNode({ ioContract: null }), makeNode({ ioContract: contract() })]) {
    const h = mount(node, { onSendEvent() {}, allowFreeformEvents: false });
    assert.equal(h.type.disabled, true);
    assert.equal(h.payload.disabled, true);
    assert.equal(h.send.disabled, true);
    assert.equal(h.status.textContent, 'No inbound event contract declared');
  }
  // Only the literal `true` enables freeform.
  const h = mount(makeNode(), { onSendEvent() {}, allowFreeformEvents: 'yes' });
  assert.equal(h.type.localName, 'select');
  assert.equal(h.send.disabled, true);
});

test('allowFreeformEvents renders an <input> with a datalist and the first name preset', () => {
  const h = mount(makeNode({ ioContract: contract('ping', 'pong', 'ping') }), { onSendEvent() {}, allowFreeformEvents: true });
  assert.equal(h.type.localName, 'input');
  assert.equal(h.type.value, 'ping');
  const list = h.form.querySelector('datalist');
  assert.ok(list);
  assert.equal(h.type.getAttribute('list'), list.getAttribute('id'));
  assert.equal(list.getAttribute('id'), 'root-event-types');
  assert.deepEqual(list.children.map(o => o.getAttribute('value')), ['ping', 'pong']);
  assert.equal(h.send.disabled, false);
});

test('allowFreeformEvents without declared names renders an enabled <input> and no datalist', () => {
  const h = mount(makeNode(), { onSendEvent() {}, allowFreeformEvents: true });
  assert.equal(h.type.localName, 'input');
  assert.equal(h.type.value, '');
  assert.equal(h.form.querySelector('datalist'), null);
  assert.equal(h.send.disabled, false);
  assert.equal(h.status.textContent, '');
});

// ---- (3) Send Event submit ------------------------------------------------------

test('invalid JSON payload is refused without calling onSendEvent', async () => {
  const calls = [];
  const h = mount(makeNode({ ioContract: contract('ping') }), { onSendEvent: (...a) => calls.push(a) });
  h.type.value = 'ping';
  h.payload.value = '{not json';
  submit(h);
  await tick();
  assert.equal(h.status.textContent, 'Event payload must be valid JSON');
  assert.equal(calls.length, 0);
  assert.equal(h.send.disabled, false);
});

test('submitting a type outside the contract (non-freeform) is a silent no-op', async () => {
  const calls = [];
  const h = mount(makeNode({ ioContract: contract('ping') }), { onSendEvent: (...a) => calls.push(a) });
  h.type.value = 'rogue';
  submit(h);
  await tick();
  assert.equal(calls.length, 0);
  assert.equal(h.status.textContent, '');
  // An empty type is likewise ignored, even when the payload is invalid JSON.
  h.type.value = '  ';
  h.payload.value = '{bad';
  submit(h);
  await tick();
  assert.equal(calls.length, 0);
  assert.equal(h.status.textContent, '');
});

test('freeform submit with a blank type is a silent no-op; any non-blank type is sent', async () => {
  const calls = [];
  const h = mount(makeNode(), { onSendEvent: (...a) => calls.push(a), allowFreeformEvents: true });
  h.type.value = '   ';
  submit(h);
  await tick();
  assert.equal(calls.length, 0);
  assert.equal(h.status.textContent, '');
  h.type.value = 'custom.event';
  submit(h);
  await tick();
  assert.deepEqual(calls, [['root.coglet1', 'custom.event', {}]]);
});

test('valid submit calls onSendEvent(address, type, parsedObject) once and reports "Event sent"', async () => {
  const calls = [];
  const h = mount(makeNode({ ioContract: contract('ping', 'pong') }), { onSendEvent: (...a) => { calls.push(a); } });
  h.type.value = 'pong';
  h.payload.value = '{"a":1,"b":[true,null]}';
  submit(h);
  await tick();
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0], ['root.coglet1', 'pong', { a: 1, b: [true, null] }]);
  assert.equal(h.status.textContent, 'Event sent');
  assert.equal(h.send.disabled, false);
});

test('default payload "{}" is sent as an empty object', async () => {
  const calls = [];
  const h = mount(makeNode({ ioContract: contract('ping') }), { onSendEvent: (...a) => calls.push(a) });
  h.type.value = 'ping';
  submit(h);
  await tick();
  assert.deepEqual(calls, [['root.coglet1', 'ping', {}]]);
});

test('a throwing or rejecting onSendEvent shows "Send event failed" and re-enables the button', async () => {
  for (const handler of [() => { throw new Error('boom'); }, async () => { throw new Error('boom'); }]) {
    const h = mount(makeNode({ ioContract: contract('ping') }), { onSendEvent: handler });
    h.type.value = 'ping';
    submit(h);
    await tick();
    assert.equal(h.status.textContent, 'Send event failed');
    assert.equal(h.send.disabled, false);
  }
});

// ---- (4) Pending dedup ----------------------------------------------------------

test('rapid double submit while the first promise is pending calls the handler once', async () => {
  const gate = deferred();
  const calls = [];
  const h = mount(makeNode({ ioContract: contract('ping') }), { onSendEvent: (...a) => { calls.push(a); return gate.promise; } });
  h.type.value = 'ping';
  submit(h);
  submit(h);
  await tick();
  assert.equal(calls.length, 1);
  assert.equal(h.send.disabled, true);
  assert.equal(h.status.textContent, '');
  gate.resolve();
  await tick();
  assert.equal(calls.length, 1);
  assert.equal(h.status.textContent, 'Event sent');
  assert.equal(h.send.disabled, false);
  // After settling, a new submit dispatches again.
  submit(h);
  await tick();
  assert.equal(calls.length, 2);
});

test('pending dedup is keyed per options+node: a re-render keeps the new button disabled until settled', async () => {
  const gate = deferred();
  const calls = [];
  const node = makeNode({ ioContract: contract('ping') });
  const options = { onSendEvent: (...a) => { calls.push(a); return gate.promise; } };
  const first = mount(node, options);
  first.type.value = 'ping';
  submit(first);
  await tick();
  assert.equal(calls.length, 1);
  // A second panel sharing the same options object and node sees the pending dispatch.
  const second = mount(node, options);
  assert.equal(second.send.disabled, true);
  second.type.value = 'ping';
  submit(second);
  await tick();
  assert.equal(calls.length, 1);
  gate.resolve();
  await tick();
  assert.equal(first.send.disabled, false);
  assert.equal(second.send.disabled, false);
  // A different options object (distinct host) is independent.
  const other = mount(node, { onSendEvent: (...a) => { calls.push(a); } });
  other.type.value = 'ping';
  submit(other);
  await tick();
  assert.equal(calls.length, 2);
});

test('pending dedup is per node address: a different node is not blocked', async () => {
  const gate = deferred();
  const calls = [];
  const options = { onSendEvent: (...a) => { calls.push(a); return gate.promise; } };
  const a = mount(makeNode({ ioContract: contract('ping') }), options);
  const b = mount(makeNode({ id: 'n2', address: 'root.coglet2', ioContract: contract('ping') }), options);
  a.type.value = 'ping'; b.type.value = 'ping';
  submit(a); submit(b);
  await tick();
  assert.deepEqual(calls.map(c => c[0]), ['root.coglet1', 'root.coglet2']);
  gate.resolve();
  await tick();
});

// ---- (5) Join Session -----------------------------------------------------------

const SESSIONS = [
  { id: 's1', model: 'gpt-x', state: 'running', tokPerMin: 120, startedAt: '10:00' },
  { id: 's2', model: 'claude-y', state: 'idle', tokPerMin: null, startedAt: '10:05' },
];

test('onJoinSession renders one Join button per session with a descriptive title', () => {
  const h = mount(makeNode({ sessions: SESSIONS }), { onJoinSession() {} });
  const buttons = joinButtons(h);
  assert.deepEqual(buttons.map(b => b.textContent), ['Join Session \u00b7 s1', 'Join Session \u00b7 s2']);
  assert.equal(buttons[0].getAttribute('title'), 'gpt-x \u00b7 running \u00b7 120 tok/m \u00b7 10:00');
  assert.equal(buttons[1].getAttribute('title'), 'claude-y \u00b7 idle \u00b7 \u2014 tok/m \u00b7 10:05');
  assert.equal(joinStatuses(h).length, 2);
  assert.ok(buttons.every(b => !b.disabled));
});

test('onJoinSession with no sessions renders no Join buttons', () => {
  const h = mount(makeNode({ sessions: [] }), { onJoinSession() {} });
  assert.equal(joinButtons(h).length, 0);
});

test('clicking Join calls onJoinSession(address, sessionId) exactly once and reports "Session joined"', async () => {
  const calls = [];
  const h = mount(makeNode({ sessions: SESSIONS }), { onJoinSession: (...a) => { calls.push(a); } });
  const [b1, b2] = joinButtons(h);
  b2.click();
  await tick();
  assert.deepEqual(calls, [['root.coglet1', 's2']]);
  const [st1, st2] = joinStatuses(h);
  assert.equal(st2.textContent, 'Session joined');
  assert.equal(st1.textContent, '');
  assert.equal(b2.disabled, false);
  b1.click();
  await tick();
  assert.deepEqual(calls, [['root.coglet1', 's2'], ['root.coglet1', 's1']]);
  assert.equal(st1.textContent, 'Session joined');
});

test('a failing onJoinSession shows "Join session failed" and re-enables the button', async () => {
  for (const handler of [() => { throw new Error('x'); }, async () => { throw new Error('x'); }]) {
    const h = mount(makeNode({ sessions: [SESSIONS[0]] }), { onJoinSession: handler });
    const [button] = joinButtons(h);
    button.click();
    await tick();
    assert.equal(joinStatuses(h)[0].textContent, 'Join session failed');
    assert.equal(button.disabled, false);
  }
});

test('rapid Join clicks while pending dispatch once and disable the button until settled', async () => {
  const gate = deferred();
  const calls = [];
  const h = mount(makeNode({ sessions: [SESSIONS[0]] }), { onJoinSession: (...a) => { calls.push(a); return gate.promise; } });
  const [button] = joinButtons(h);
  button.click();
  button.click();
  await tick();
  assert.equal(calls.length, 1);
  assert.equal(button.disabled, true);
  gate.resolve();
  await tick();
  assert.equal(calls.length, 1);
  assert.equal(button.disabled, false);
  assert.equal(joinStatuses(h)[0].textContent, 'Session joined');
});

test('Send Event and Join Session dispatches do not block each other', async () => {
  const gate = deferred();
  const sent = [], joined = [];
  const h = mount(makeNode({ ioContract: contract('ping'), sessions: [SESSIONS[0]] }), {
    onSendEvent: (...a) => { sent.push(a); return gate.promise; },
    onJoinSession: (...a) => { joined.push(a); },
  });
  h.type.value = 'ping';
  submit(h);
  joinButtons(h)[0].click();
  await tick();
  assert.equal(sent.length, 1);
  assert.deepEqual(joined, [['root.coglet1', 's1']]);
  gate.resolve();
  await tick();
});

// ---- (6) Redraws ----------------------------------------------------------------

function mountLive(options, ...names) {
  const node = makeNode({ ioContract: contract(...names) });
  const h = mount(node, options);
  const model = { scope: 'test', nodes: new Map([['n1', node], ['n2', makeNode({ id: 'n2', address: 'root.coglet2', ioContract: contract(...names) })]]), edges: [] };
  const select = (id = 'n1') => h.panel.render(model, new Set([id]));
  const redraw = (over = {}) => {
    const event = { kind: 'signal', type: 'tick', ts: 't', ageMin: 0, summary: '', payload: '' };
    Object.assign(node, { telemetry: { ...node.telemetry, events: [...node.telemetry.events, event] } }, over);
    select();
  };
  const drawer = () => h.root.querySelector('.send-event');
  return { ...h, select, redraw, current: drawer };
}

test('redraw with a new event keeps the open drawer, the draft, the pending send and its status', async () => {
  const gate = deferred();
  const h = mountLive({ onSendEvent: () => gate.promise }, 'ping', 'pong');
  h.drawer.open = true;
  h.type.value = 'pong';
  h.payload.value = '{"a":1}';
  submit(h);
  h.redraw();
  assert.equal(h.current(), h.drawer);
  assert.equal(h.drawer.open, true);
  assert.equal(h.type.value, 'pong');
  assert.equal(h.payload.value, '{"a":1}');
  assert.equal(h.send.disabled, true);
  gate.resolve();
  await tick();
  h.redraw();
  assert.equal(h.status.textContent, 'Event sent');
  assert.equal(h.send.disabled, false);
});

test('a changed subtitle is shown and keeps the event draft, the memory query and the log filter', () => {
  const h = mountLive({ onSendEvent() {}, onQueryMemories: async () => [] }, 'ping', 'pong');
  const state = () => h.root.querySelector('.sp-state').textContent;
  const tab = key => h.root.querySelectorAll('button').find(b => b.dataset.tab === key).click();
  const filter = () => h.root.querySelector('.log-filter-input');
  h.drawer.open = true;
  h.type.value = 'pong';
  h.payload.value = '{"a":1}';
  h.redraw({ telemetry: { ...EMPTY_TELEMETRY, logs: [{ ts: 't', ageMin: 0, level: 'INFO', source: 's', msg: 'm', fields: '' }] } }); // without logs there is no filter
  filter().value = 'timeout';
  filter().dispatch('input');
  h.redraw({ subtitle: 'connecting' });
  assert.equal(state(), 'connecting');
  assert.equal(h.current(), h.drawer);
  assert.deepEqual([h.drawer.open, h.type.value, h.payload.value], [true, 'pong', '{"a":1}']);
  assert.equal(filter().getAttribute('value'), 'timeout');
  tab('memories');
  const query = () => h.root.querySelector('.memories-panel').querySelector('input');
  const field = query();
  field.value = 'deploys';
  h.redraw({ subtitle: 'offline' });
  assert.equal(state(), 'offline');
  assert.equal(query(), field);
  assert.equal(field.value, 'deploys');
});

test('a send that ends after the contract has gone leaves Send disabled', async () => {
  const gate = deferred();
  const h = mountLive({ onSendEvent: () => gate.promise }, 'ping');
  submit(h);
  h.redraw({ ioContract: contract() });
  gate.resolve();
  await tick();
  assert.equal(h.send.disabled, true);
});

test('changing the selection drops the draft', () => {
  const h = mountLive({ onSendEvent() {} }, 'ping', 'pong');
  h.drawer.open = true;
  h.type.value = 'pong';
  h.payload.value = '{"a":1}';
  h.select('n2'); h.select('n1');
  const next = h.current();
  assert.notEqual(next, h.drawer);
  assert.equal(next.open, false);
  assert.equal(next.querySelector('select').value, 'ping');
  assert.equal(next.querySelector('textarea').value, '{}');
});

test('a removed request name does not stay chosen and nothing else is sent in its place', async () => {
  for (const allowFreeformEvents of [false, true]) {
    const calls = [];
    const h = mountLive({ onSendEvent: (...a) => calls.push(a), allowFreeformEvents }, 'ping', 'pong');
    h.type.value = 'pong';
    h.redraw({ ioContract: contract('ping', 'other') });
    h.redraw({ ioContract: contract('ping') });
    assert.equal(h.type.value, '');
    assert.equal(h.status.textContent, 'The chosen event type is no longer declared');
    submit(h);
    await tick();
    assert.equal(calls.length, 0);
  }
});

test('the drawer follows a contract that goes away and comes back, and keeps the payload', () => {
  const h = mountLive({ onSendEvent() {} }, 'ping');
  h.payload.value = '[1]';
  h.redraw({ ioContract: contract() });
  assert.equal(h.send.disabled, true);
  assert.equal(h.status.textContent, 'No inbound event contract declared');
  h.redraw({ ioContract: contract('pong') });
  assert.equal(h.send.disabled, false);
  assert.equal(h.status.textContent, '');
  assert.equal(h.type.value, '');
  assert.equal(h.payload.value, '[1]');
});

test('a freeform type that was never declared outlasts a change of the contract', () => {
  const h = mountLive({ onSendEvent() {}, allowFreeformEvents: true }, 'ping');
  h.type.value = 'custom.event';
  h.redraw({ ioContract: contract('pong') });
  assert.equal(h.type.value, 'custom.event');
});
