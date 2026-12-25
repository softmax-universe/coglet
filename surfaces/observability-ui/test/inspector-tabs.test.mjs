import assert from 'node:assert/strict';
import test from 'node:test';

// ---- Minimal DOM stub (own copy of the pattern in panel.test.mjs) -----------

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
    if (k === 'class') this.className = s;
  }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  set textContent(t) { this.children = []; this._text = String(t); }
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
    const results = [];
    for (const fn of this.listeners.get(type) || []) results.push(fn(e));
    return Promise.all(results);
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
  if (sel.includes('.')) {
    const [tag, cls] = sel.split('.');
    return n.localName === tag && n.className.split(/\s+/).includes(cls);
  }
  return n.localName === sel;
}
class StubDialog extends StubNode {
  showModal() { this.open = true; }
  close() { this.open = false; }
}

globalThis.document = {
  createElement: tag => (tag === 'dialog' ? new StubDialog(tag) : new StubNode(tag)),
  createElementNS: (ns, tag) => new StubNode(tag, ns),
  createTextNode: t => new StubText(t),
};

const { createPanel } = await import('../panel.mjs');

// ---- Helpers ----------------------------------------------------------------

const EMPTY_TELEMETRY = { metrics: [], events: [], logs: [], patches: [], memories: [] };
function makeNode(i, telemetry = {}) {
  return {
    id: `n${i}`, address: `root.coglet${i}`, label: `Coglet ${i}`, description: `desc ${i}`,
    kind: 'coglet', status: 'ok', sessions: [], parentId: null,
    telemetry: { ...EMPTY_TELEMETRY, ...telemetry },
    ioContract: null,
  };
}
function makeModel(nodes, scope = 'test') {
  return { scope, nodes: new Map(nodes.map(n => [n.id, n])), edges: [] };
}
function setup(nodes, options = {}) {
  const root = new StubNode('div');
  root.id = 'root';
  const callbacks = { onClearSelection() {}, onZoomToNode() {}, onSelectSingle() {}, onToggleMulti() {}, onFocusAndSelect() {} };
  const panel = createPanel(root, callbacks, options);
  const model = makeModel(nodes);
  const tabBtns = root.querySelectorAll('button').filter(b => b.getAttribute('role') === 'tab');
  const tab = name => tabBtns.find(b => b.dataset.tab === name);
  const body = root.querySelector('.sp-body');
  const select = (...ids) => panel.render(model, new Set(ids));
  const open = name => tab(name).click();
  const form = () => body.querySelector('form');
  const result = () => body.querySelector('.memories-panel').querySelector('div');
  const submitBtn = () => form().querySelector('button');
  const submit = (value = '') => {
    form().querySelector('input').value = value;
    return form().dispatch('submit');
  };
  return { root, panel, model, tabBtns, tab, body, select, open, form, result, submitBtn, submit };
}
// A promise whose settlement the test controls.
function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}
const tick = () => new Promise(r => setImmediate(r));
const selectedTab = h => h.tabBtns.filter(b => b.getAttribute('aria-selected') === 'true').map(b => b.dataset.tab);

// ---- (1) Memories rendering -------------------------------------------------

test('memories: undefined -> no tab without a query; with one, "Memory access not enabled by host"', () => {
  const without = setup([makeNode(1, { memories: undefined })]);
  without.select('n1');
  assert.equal(without.tab('memories').hidden, true);
  const h = setup([makeNode(1, { memories: undefined })], { onQueryMemories: async () => [] });
  h.select('n1');
  assert.equal(h.tab('memories').hidden, false);
  h.open('memories');
  assert.equal(h.result().textContent, 'Memory access not enabled by host');
});

test('memories: empty list -> "No memories"', () => {
  const h = setup([makeNode(1, { memories: [] })]);
  h.select('n1'); h.open('memories');
  assert.equal(h.result().textContent, 'No memories');
});

test('memories: entries render h4 "id · ts · summary" (falsy parts omitted) and content in <pre>', () => {
  const h = setup([makeNode(1, {
    memories: [
      { id: 'm1', ts: '10:00', summary: 'first', content: 'body one' },
      { id: 'm2', ts: '', summary: 'no ts', content: 'body two' },
      { id: '', ts: '', summary: '', content: 'only content' },
      { id: 'm4', ts: '', summary: '', content: '<script>alert(1)</script>' },
    ],
  })]);
  h.select('n1'); h.open('memories');
  const articles = h.result().querySelectorAll('article');
  assert.equal(articles.length, 4);
  const heads = articles.map(a => a.querySelector('h4').textContent);
  assert.deepEqual(heads, ['m1 · 10:00 · first', 'm2 · no ts', '', 'm4']);
  assert.equal(articles[0].querySelector('pre').textContent, 'body one');
  // Content is inert text: a single text node, no element children created from markup.
  const pre = articles[3].querySelector('pre');
  assert.equal(pre.textContent, '<script>alert(1)</script>');
  assert.equal(pre.children.length, 0);
  assert.equal(articles[3].querySelectorAll('script').length, 0);
});

// ---- (2) Query form presence ------------------------------------------------

test('memories form: appears for exactly one selected node when onQueryMemories is a function', () => {
  const h = setup([makeNode(1)], { onQueryMemories: async () => [] });
  h.select('n1'); h.open('memories');
  assert.ok(h.form());
  assert.equal(h.submitBtn().textContent, 'Query memories');
});

test('memories form: absent without onQueryMemories or with a non-function value', () => {
  for (const options of [{}, { onQueryMemories: 'nope' }, { onQueryMemories: null }]) {
    const h = setup([makeNode(1)], options);
    h.select('n1'); h.open('memories');
    assert.equal(h.form(), null, JSON.stringify(options));
  }
});

test('memories form: multi-select shows no form', () => {
  const h = setup([makeNode(1), makeNode(2)], { onQueryMemories: async () => [] });
  h.select('n1', 'n2'); h.open('memories');
  assert.ok(h.body.querySelector('.memories-panel'));
  assert.equal(h.form(), null);
});

// ---- (3) Submit lifecycle ---------------------------------------------------

test('memories submit: passes (address, query), shows Loading with button disabled, then draws normalized results', async () => {
  const d = deferred();
  const calls = [];
  const h = setup([makeNode(1)], { onQueryMemories: (...args) => { calls.push(args); return d.promise; } });
  h.select('n1'); h.open('memories');
  const done = h.submit('needle');
  assert.deepEqual(calls, [['root.coglet1', 'needle']]);
  assert.equal(h.result().textContent, 'Loading memories…');
  assert.equal(h.submitBtn().disabled, true);

  d.resolve([{ id: 'q1', ts: 't', summary: 's', content: 'c', extra: 'dropped' }, null, 7]);
  await done;
  const articles = h.result().querySelectorAll('article');
  assert.equal(articles.length, 1); // non-object entries filtered by normalizeMemories
  assert.equal(articles[0].querySelector('h4').textContent, 'q1 · t · s');
  assert.equal(articles[0].querySelector('pre').textContent, 'c');
  assert.equal(h.submitBtn().disabled, false);
});

test('memories submit: empty array result draws "No memories" and re-enables', async () => {
  const h = setup([makeNode(1)], { onQueryMemories: async () => [] });
  h.select('n1'); h.open('memories');
  await h.submit('x');
  assert.equal(h.result().textContent, 'No memories');
  assert.equal(h.submitBtn().disabled, false);
});

test('memories submit: preventDefault is called on the submit event', async () => {
  const h = setup([makeNode(1)], { onQueryMemories: async () => [] });
  h.select('n1'); h.open('memories');
  let prevented = 0;
  h.form().querySelector('input').value = 'q';
  await h.form().dispatch('submit', { preventDefault() { prevented++; } });
  assert.equal(prevented, 1);
});

test('memories submit: rejected promise shows "Memory query failed" and re-enables', async () => {
  const h = setup([makeNode(1)], { onQueryMemories: async () => { throw new Error('boom'); } });
  h.select('n1'); h.open('memories');
  await h.submit('x');
  assert.equal(h.result().textContent, 'Memory query failed');
  assert.equal(h.submitBtn().disabled, false);
});

test('memories submit: synchronous throw from the host is also reported as failure', async () => {
  const h = setup([makeNode(1)], { onQueryMemories: () => { throw new Error('sync'); } });
  h.select('n1'); h.open('memories');
  await h.submit('x');
  assert.equal(h.result().textContent, 'Memory query failed');
  assert.equal(h.submitBtn().disabled, false);
});

test('memories submit: non-array result normalizes to undefined -> "Memory access not enabled by host"', async () => {
  // Pins current behavior: a host resolving with a non-array (e.g. null) is rendered as
  // "not enabled" rather than "No memories" / "failed", because normalizeMemories maps
  // non-arrays to undefined and draw(undefined) is the not-enabled message.
  const h = setup([makeNode(1)], { onQueryMemories: async () => null });
  h.select('n1'); h.open('memories');
  await h.submit('x');
  assert.equal(h.result().textContent, 'Memory access not enabled by host');
});

// ---- (4) Race fencing -------------------------------------------------------

test('race: an older query resolving after a newer one was issued is ignored', async () => {
  const pending = [];
  const h = setup([makeNode(1)], { onQueryMemories: () => { const d = deferred(); pending.push(d); return d.promise; } });
  h.select('n1'); h.open('memories');
  const first = h.submit('old');
  const second = h.submit('new');
  assert.equal(pending.length, 2);

  pending[1].resolve([{ id: 'new', content: 'N' }]);
  await second;
  assert.equal(h.result().querySelector('h4').textContent, 'new');

  pending[0].resolve([{ id: 'old', content: 'O' }]);
  await first;
  assert.equal(h.result().querySelectorAll('article').length, 1);
  assert.equal(h.result().querySelector('h4').textContent, 'new');
});

test('race: an older query resolving while the newer one is still loading does not clobber "Loading"', async () => {
  const pending = [];
  const h = setup([makeNode(1)], { onQueryMemories: () => { const d = deferred(); pending.push(d); return d.promise; } });
  h.select('n1'); h.open('memories');
  const first = h.submit('old');
  const second = h.submit('new');
  pending[0].resolve([{ id: 'old' }]);
  await first;
  assert.equal(h.result().textContent, 'Loading memories…');
  pending[1].resolve([{ id: 'new' }]);
  await second;
  assert.equal(h.result().querySelector('h4').textContent, 'new');
});

test('race: an older failure after a newer query is issued does not show "Memory query failed"', async () => {
  const pending = [];
  const h = setup([makeNode(1)], { onQueryMemories: () => { const d = deferred(); pending.push(d); return d.promise; } });
  h.select('n1'); h.open('memories');
  const first = h.submit('old');
  const second = h.submit('new');
  pending[1].resolve([{ id: 'new' }]);
  await second;
  pending[0].reject(new Error('late'));
  await first;
  assert.equal(h.result().querySelector('h4').textContent, 'new');
  assert.ok(!h.result().textContent.includes('failed'));
});

test('race: result arriving after render() bumped the generation is ignored', async () => {
  const d = deferred();
  const h = setup([makeNode(1), makeNode(2)], { onQueryMemories: () => d.promise });
  h.select('n1'); h.open('memories');
  const staleResult = h.result();
  const done = h.submit('x');
  assert.equal(staleResult.textContent, 'Loading memories…');

  h.select('n2'); // selection change -> generation bump and tab reset to overview
  d.resolve([{ id: 'late', content: 'L' }]);
  await done;
  assert.equal(staleResult.querySelectorAll('article').length, 0);
  assert.equal(staleResult.textContent, 'Loading memories…'); // detached node left untouched
  assert.equal(h.body.querySelector('.memories-panel'), null);
});

test('an update of the same selection keeps a query under way, whether or not it redraws', async () => {
  for (const changes of [false, true]) {
    const d = deferred(), node = makeNode(1);
    const h = setup([node], { onQueryMemories: () => d.promise });
    h.select('n1'); h.open('memories');
    const result = h.result(), done = h.submit('x');
    Object.assign(node, { stats: { at: 2, steps: 5 } }, changes && { description: 'something new' });
    h.select('n1');
    d.resolve([{ id: 'late' }]);
    await done;
    assert.equal(result.querySelectorAll('article').length, 1);
    assert.equal(h.result(), result);
  }
});

test('a host section that cannot be compared is drawn on each update', () => {
  const loop = { type: 'unknown' };
  loop.self = loop;
  const h = setup([{ ...makeNode(1), cogletType: 'x' }], { cogletViews: { x: { inspectorSections: () => [loop] } } });
  h.select('n1');
  const first = h.body.children[0];
  h.select('n1');
  assert.ok(first && h.body.children[0] !== first);
});

const EVENT = { kind: 'signal', type: 'tick', ts: 't', ageMin: 0, summary: '', payload: '' };
const redraw = (h, node) => {
  node.telemetry = { ...node.telemetry, events: [...node.telemetry.events, EVENT] };
  h.select(node.id);
};

test('redraw with a new event keeps the query text, the pending answer and the results', async () => {
  const d = deferred(), node = makeNode(1);
  const h = setup([node], { onQueryMemories: () => d.promise });
  h.select('n1'); h.open('memories');
  const done = h.submit('needle'), section = h.body.querySelector('.memories-panel');
  redraw(h, node);
  assert.notEqual(h.body.querySelector('.memories-panel'), section);
  assert.equal(h.form().querySelector('input').value, 'needle');
  assert.equal(h.result().textContent, 'Loading memories…');
  assert.equal(h.submitBtn().disabled, true);
  d.resolve([{ id: 'q1' }]);
  await done;
  assert.equal(h.result().querySelector('h4').textContent, 'q1');
  redraw(h, node);
  h.open('overview'); h.open('memories');
  assert.equal(h.result().querySelector('h4').textContent, 'q1');
});

test('before a query, a redraw shows the memories the node has now', () => {
  const node = makeNode(1);
  const h = setup([node], { onQueryMemories: async () => [] });
  h.select('n1'); h.open('memories');
  node.telemetry = { ...node.telemetry, memories: [{ id: 'm1' }] };
  h.select('n1');
  assert.equal(h.result().querySelector('h4').textContent, 'm1');
});

test('changing the selection drops the query text, the results and a late answer', async () => {
  const d = deferred();
  let calls = 0;
  const h = setup([makeNode(1), makeNode(2)], { onQueryMemories: () => (calls++ ? d.promise : Promise.resolve([{ id: 'first' }])) });
  h.select('n1'); h.open('memories');
  await h.submit('one');
  const done = h.submit('two');
  h.select('n2'); h.select('n1'); h.open('memories');
  d.resolve([{ id: 'late' }]);
  await done;
  assert.equal(h.form().querySelector('input').value, '');
  assert.equal(h.result().textContent, 'No memories');
});

test('a redraw gives the memory query its focus and caret back', () => {
  const node = makeNode(1);
  const h = setup([node], { onQueryMemories: async () => [] });
  h.select('n1'); h.open('memories');
  const input = h.form().querySelector('input'), doc = { activeElement: input };
  let range;
  Object.assign(input, { selectionStart: 1, selectionEnd: 3, selectionDirection: 'forward', setSelectionRange: (...a) => { range = a; } });
  h.body.getRootNode = () => doc;
  redraw(h, node);
  assert.equal(input.focused, true);
  assert.deepEqual(range, [1, 3, 'forward']);
});

test('race: a rejection after render() generation bump is ignored', async () => {
  const d = deferred();
  const h = setup([makeNode(1), makeNode(2)], { onQueryMemories: () => d.promise });
  h.select('n1'); h.open('memories');
  const staleResult = h.result();
  const done = h.submit('x');
  h.select('n2');
  d.reject(new Error('late'));
  await done;
  assert.notEqual(staleResult.textContent, 'Memory query failed');
});

test('race: resetState() bumps generation and drops in-flight results', async () => {
  const d = deferred();
  const h = setup([makeNode(1)], { onQueryMemories: () => d.promise });
  h.select('n1'); h.open('memories');
  const staleResult = h.result();
  const done = h.submit('x');
  h.panel.resetState();
  d.resolve([{ id: 'late' }]);
  await done;
  assert.equal(staleResult.querySelectorAll('article').length, 0);
});

// ---- (5) Patches ------------------------------------------------------------

test('patches: no patches -> "No patches"', () => {
  const h = setup([makeNode(1, { patches: [] })]);
  h.select('n1'); h.open('patches');
  const sec = h.body.querySelector('.patches-panel');
  assert.equal(sec.querySelector('h3').textContent, 'Patches');
  assert.equal(sec.querySelector('.obs-empty').textContent, 'No patches');
  assert.equal(sec.querySelectorAll('details').length, 0);
});

test('patches: absent history -> no tab, not "No patches"', () => {
  const h = setup([makeNode(1, { patches: undefined })]);
  h.select('n1');
  assert.equal(h.tab('patches').hidden, true);
  assert.equal(h.body.querySelector('.patches-panel'), null);
});

test('patches: multi-select with nothing to list and an absent history has no tab; given ones are listed', () => {
  const patch = { id: 'a', ts: '', summary: '', author: '', status: '', diff: 'd1' };
  const h = setup([makeNode(1, { patches: [] }), makeNode(2, { patches: undefined }), makeNode(3, { patches: [patch] })]);
  h.select('n1', 'n2');
  assert.equal(h.tab('patches').hidden, true);
  h.select('n2', 'n3'); h.open('patches');
  assert.equal(h.tab('patches').hidden, false);
  assert.equal(h.body.querySelector('.patches-panel').querySelector('.obs-empty'), null);
  assert.deepEqual(h.body.querySelector('.patches-panel').querySelectorAll('summary').map(s => s.textContent), ['a']);
});

test('patches: each patch renders details>summary joined with " · " (empties skipped) and raw diff in pre.patch-diff', () => {
  const diffA = '--- a/x\n+++ b/x\n@@ -1 +1 @@\n-<b>old</b>\n+new\n';
  const h = setup([makeNode(1, {
    patches: [
      { id: 'p1', ts: '09:00', summary: 'fix', author: 'ann', status: 'applied', diff: diffA },
      { id: 'p2', ts: '', summary: '', author: 'bob', status: '', diff: 'raw2' },
    ],
  })]);
  h.select('n1'); h.open('patches');
  const details = h.body.querySelector('.patches-panel').querySelectorAll('details');
  assert.equal(details.length, 2);
  assert.equal(details[0].children[0].localName, 'summary');
  assert.equal(details[0].children[0].textContent, 'p1 · 09:00 · fix · ann · applied');
  assert.equal(details[1].children[0].textContent, 'p2 · bob');
  const pre = details[0].querySelector('pre');
  assert.equal(pre.className, 'patch-diff');
  assert.equal(pre.textContent, diffA); // verbatim, markup not interpreted
  assert.equal(pre.children.length, 0);
  assert.equal(details[1].querySelector('pre').textContent, 'raw2');
});

test('patches: multi-select aggregates patches from every selected node', () => {
  const h = setup([
    makeNode(1, { patches: [{ id: 'a', ts: '', summary: '', author: '', status: '', diff: 'd1' }] }),
    makeNode(2, { patches: [{ id: 'b', ts: '', summary: '', author: '', status: '', diff: 'd2' }] }),
  ]);
  h.select('n1', 'n2'); h.open('patches');
  const sums = h.body.querySelector('.patches-panel').querySelectorAll('summary').map(s => s.textContent);
  assert.deepEqual(sums, ['a', 'b']);
});

// ---- (6) Tab keyboard & selection reset -------------------------------------
// Note: the tablist has three tabs (Overview, Patches, Memories). ArrowRight/Left wrap across all
// three, so "Overview<->Memories" wraparound is Overview --ArrowLeft--> Memories and
// Memories --ArrowRight--> Overview; Patches sits between them.

function press(h, from, key) {
  let prevented = 0;
  h.tab(from).dispatch('keydown', { key, preventDefault() { prevented++; } });
  return prevented;
}

test('tab order is Overview, Patches, Memories with Overview selected by default', () => {
  const h = setup([makeNode(1)]);
  h.select('n1');
  assert.deepEqual(h.tabBtns.map(b => b.dataset.tab), ['overview', 'patches', 'memories']);
  assert.deepEqual(selectedTab(h), ['overview']);
  assert.equal(h.tab('overview').getAttribute('role'), 'tab');
});

test('tab keyboard: ArrowLeft from Overview wraps to Memories; ArrowRight from Memories wraps to Overview', () => {
  const h = setup([makeNode(1)]);
  h.select('n1');
  assert.equal(press(h, 'overview', 'ArrowLeft'), 1);
  assert.deepEqual(selectedTab(h), ['memories']);
  assert.equal(h.tab('memories').focused, true);
  assert.equal(press(h, 'memories', 'ArrowRight'), 1);
  assert.deepEqual(selectedTab(h), ['overview']);
  assert.equal(h.tab('overview').focused, true);
});

test('tab keyboard: ArrowRight/ArrowLeft step through the middle Patches tab', () => {
  const h = setup([makeNode(1)]);
  h.select('n1');
  press(h, 'overview', 'ArrowRight');
  assert.deepEqual(selectedTab(h), ['patches']);
  press(h, 'patches', 'ArrowRight');
  assert.deepEqual(selectedTab(h), ['memories']);
  press(h, 'memories', 'ArrowLeft');
  assert.deepEqual(selectedTab(h), ['patches']);
  press(h, 'patches', 'ArrowLeft');
  assert.deepEqual(selectedTab(h), ['overview']);
});

test('tab keyboard: Home -> Overview, End -> Memories', () => {
  const h = setup([makeNode(1)]);
  h.select('n1');
  assert.equal(press(h, 'overview', 'End'), 1);
  assert.deepEqual(selectedTab(h), ['memories']);
  assert.equal(h.tab('memories').focused, true);
  assert.equal(press(h, 'memories', 'Home'), 1);
  assert.deepEqual(selectedTab(h), ['overview']);
  press(h, 'overview', 'Home'); // already first: stays
  assert.deepEqual(selectedTab(h), ['overview']);
});

test('tab keyboard: other keys are ignored without preventDefault', () => {
  const h = setup([makeNode(1)]);
  h.select('n1');
  for (const key of ['Enter', ' ', 'Tab', 'ArrowUp', 'ArrowDown', 'a', 'Escape', 'PageDown']) {
    assert.equal(press(h, 'overview', key), 0, key);
    assert.deepEqual(selectedTab(h), ['overview'], key);
  }
  assert.equal(h.tab('overview').focused, undefined);
  assert.equal(h.tab('memories').focused, undefined);
});

test('tab roving tabindex: selected tab 0, others -1, tracks the active tab', () => {
  const h = setup([makeNode(1)]);
  h.select('n1');
  const idx = () => h.tabBtns.map(b => b.tabIndex);
  assert.deepEqual(idx(), [0, -1, -1]);
  h.open('patches');
  assert.deepEqual(idx(), [-1, 0, -1]);
  assert.deepEqual(h.tabBtns.map(b => b.getAttribute('aria-selected')), ['false', 'true', 'false']);
  h.open('memories');
  assert.deepEqual(idx(), [-1, -1, 0]);
  assert.deepEqual(h.tabBtns.map(b => b.getAttribute('aria-selected')), ['false', 'false', 'true']);
});

test('tab reset: changing the selected node set resets to Overview; same-selection rerender keeps the tab', () => {
  const h = setup([makeNode(1), makeNode(2)]);
  h.select('n1'); h.open('memories');
  assert.deepEqual(selectedTab(h), ['memories']);

  h.select('n1'); // same selection rerender
  assert.deepEqual(selectedTab(h), ['memories']);
  assert.ok(h.body.querySelector('.memories-panel'));

  h.select('n2'); // different node
  assert.deepEqual(selectedTab(h), ['overview']);
  assert.equal(h.body.querySelector('.memories-panel'), null);

  h.open('patches');
  h.select('n1', 'n2'); // grows to multi-select
  assert.deepEqual(selectedTab(h), ['overview']);
});

test('tab reset: changing the model scope resets to Overview', () => {
  const nodes = [makeNode(1)];
  const h = setup(nodes);
  h.select('n1'); h.open('patches');
  assert.deepEqual(selectedTab(h), ['patches']);
  h.panel.render(makeModel(nodes, 'other-scope'), new Set(['n1']));
  assert.deepEqual(selectedTab(h), ['overview']);
  h.open('memories');
  h.panel.render(makeModel(nodes, 'other-scope'), new Set(['n1'])); // same scope, same selection
  assert.deepEqual(selectedTab(h), ['memories']);
});

test('tab: toolbar is hidden outside Overview', () => {
  const h = setup([makeNode(1, { metrics: [{ key: 'a', shortLabel: 'A', unit: '', windows: {} }] })]);
  const toolbar = h.root.querySelector('.telemetry-bar');
  h.select('n1');
  assert.equal(toolbar.hidden, false);
  h.open('patches');
  assert.equal(toolbar.hidden, true);
  h.tab('overview').click();
  assert.equal(toolbar.hidden, false);
});
