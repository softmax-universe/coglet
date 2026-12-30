// Optional host inspector tab regressions; focus-aware DOM mirrors offered-tabs.test.mjs.
import assert from 'node:assert/strict';
import test from 'node:test';

// A DOM stub that knows where the focus is. As in a browser, an element that leaves the
// page or gets hidden loses it (`focused()` then says null).
let active = null;
class Node {
  constructor(tag) {
    Object.assign(this, { localName: tag, children: [], parentNode: null, attrs: new Map(), listeners: new Map(),
      _text: '', hidden: false, value: '', open: false, className: '', style: {}, dataset: {} });
    this.classList = { toggle() {}, contains: name => this.className.split(' ').includes(name) };
  }
  setAttribute(k, v) {
    this.attrs.set(k, String(v));
    if (k.startsWith('data-')) this.dataset[k.slice(5)] = String(v);
    if (k === 'class') this.className = String(v);
  }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  removeAttribute(k) { this.attrs.delete(k); }
  set textContent(t) { this.replaceChildren(); this._text = String(t); }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) {
    for (const it of items) {
      const node = typeof it === 'string' ? Object.assign(new Node('#text'), { _text: it }) : it;
      node.remove();
      node.parentNode = this;
      this.children.push(node);
    }
  }
  replaceChildren(...items) { for (const c of [...this.children]) c.remove(); this._text = ''; this.append(...items); }
  replaceWith(node) { const at = this.parentNode; at.children[at.children.indexOf(this)] = node; node.parentNode = at; this.parentNode = null; }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter(c => c !== this);
    this.parentNode = null;
  }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) || []), fn]); }
  dispatch(type, event = {}) { for (const fn of this.listeners.get(type) || []) fn({ type, preventDefault() {}, ...event }); }
  click() { this.dispatch('click'); }
  focus() { if (shows(this)) active = this; }
  getRootNode() { return { get activeElement() { return active; } }; }
  *walk() { yield this; for (const c of this.children) yield* c.walk(); }
  querySelectorAll(sel) {
    const matches = n => sel.startsWith('.') ? n.className.split(' ').includes(sel.slice(1))
      : sel === 'details[data-key]' ? n.localName === 'details' && 'key' in n.dataset
        : sel === '[data-focus]' ? n.attrs.has('data-focus') : n.localName === sel;
    return [...this.walk()].filter(n => n !== this && matches(n));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}
let page = null;
function shows(node) {
  while (node && node !== page && !node.hidden) node = node.parentNode;
  return node === page;
}
const focused = () => (active && shows(active) ? active : null);

globalThis.document = {
  createElement: tag => new Node(tag),
  createElementNS: (ns, tag) => new Node(tag),
  createTextNode: t => Object.assign(new Node('#text'), { _text: t }),
};
const { createPanel } = await import('../panel.mjs');

const makeNode = (i, telemetry = {}) => ({
  id: `n${i}`, address: `root.c${i}`, label: `C ${i}`, description: '', kind: 'coglet', status: 'ok', sessions: [],
  parentId: null, ioContract: null, telemetry: { metrics: [], events: [], logs: [], ...telemetry },
});

function setup(nodes, options = {}) {
  active = null;
  page = new Node('div');
  const panel = createPanel(page, { onClearSelection() {}, onZoomToNode() {} }, options);
  const model = { scope: 's', nodes: new Map(nodes.map(n => [n.id, n])), edges: [] };
  const tabs = page.querySelectorAll('button').filter(b => b.getAttribute('role') === 'tab');
  const h = {
    options, tabs, panel, model,
    bar: page.querySelector('.inspector-tabs'),
    title: page.querySelector('h2'),
    body: page.querySelector('.sp-body'),
    tab: name => tabs.find(t => t.dataset.tab === name),
    offered: () => (h.bar.hidden ? [] : tabs.filter(t => !t.hidden).map(t => t.dataset.tab)),
    chosen: () => tabs.filter(t => t.getAttribute('aria-selected') === 'true').map(t => t.dataset.tab),
    select: (...ids) => panel.render(model, new Set(ids.length ? ids : ['n1'])),
    press: (from, key) => h.tab(from).dispatch('keydown', { key }),
  };
  return h;
}


const tick = () => new Promise(resolve => setImmediate(resolve));
const sections = text => [{ type: 'kv', title: 'Host content', items: [['Value', text]] }];
const tabDef = (extra = {}) => ({ key: 'host', label: '<img src=x>', render: () => sections('<script>data</script>'), ...extra });

test('host API validates stable keys and collisions before creating DOM', () => {
  for (const inspectorTabs of [null, {}, [tabDef({ key: 'overview' })], [tabDef(), tabDef()],
    [tabDef({ key: 'bad key' })], [tabDef({ label: '' })], [tabDef({ render: null })], [tabDef({ available: true })]]) {
    assert.throws(() => setup([makeNode(1)], { inspectorTabs }), TypeError);
    assert.equal(page.children.length, 0);
  }
});

test('host selection, literal label/data, keyboard navigation, multi-selection and disappearance', async () => {
  let visible = true, cleaned = 0;
  const h = setup([makeNode(1), makeNode(2)], { inspectorTabs: [tabDef({
    available: ({ nodes }) => visible && nodes.length === 1,
    render: ({ onCleanup }) => { onCleanup(() => cleaned++); return sections('<script>data</script>'); },
  }), tabDef({ key: 'multi', label: 'Multi', available: ({ nodes }) => nodes.length > 1 })] });
  h.select();
  assert.deepEqual(h.offered(), ['overview', 'host']);
  assert.equal(h.tab('host').textContent, '<img src=x>');
  for (const [from, key, to] of [['overview', 'End', 'host'], ['host', 'ArrowRight', 'overview'],
    ['overview', 'ArrowLeft', 'host'], ['host', 'Home', 'overview']]) {
    h.press(from, key); assert.deepEqual(h.chosen(), [to]); assert.equal(focused(), h.tab(to));
  }
  h.tab('host').click(); await tick();
  assert.match(h.body.textContent, /<script>data<\/script>/);
  assert.equal(h.body.querySelector('script'), null);
  h.tab('host').focus(); visible = false; h.select();
  assert.deepEqual(h.chosen(), ['overview']); assert.equal(focused(), h.title);
  assert.equal(cleaned, 3); // End, ArrowLeft and the final click each mounted it.
  h.select('n1', 'n2'); assert.deepEqual(h.offered(), ['overview', 'multi']);
  h.tab('multi').click(); await tick(); assert.match(h.body.textContent, /data/);
});

test('each retirement refuses pending results and late cleanup, even if abort is ignored', async () => {
  for (const outcome of ['resolve', 'reject']) for (const reason of ['selection', 'scope', 'model', 'destroy', 'reset', 'answers', 'tab', 'vanish', 'clear']) {
    let resolve, reject, context, cleaned = 0, visible = true;
    const h = setup([makeNode(1), makeNode(2)], { inspectorTabs: [tabDef({
      available: () => visible,
      render: c => { context = c; c.onCleanup(() => cleaned++); return new Promise((yes, no) => { resolve = yes; reject = no; }); },
    })] });
    h.select(); h.tab('host').click();
    const old = h.body.querySelector('.host-inspector-tab');
    const prior = context, finish = resolve, fail = reject;
    assert.equal(old.textContent, 'Loading…');
    if (reason === 'selection') h.select('n2');
    if (reason === 'scope') { h.model.scope = 'other'; h.select(); }
    if (reason === 'model') h.panel.render({ ...h.model, nodes: new Map([['n1', { ...makeNode(1), status: 'changed' }]]) }, new Set(['n1']));
    if (reason === 'destroy') h.panel.destroy();
    if (reason === 'reset') h.panel.resetState();
    if (reason === 'answers') h.panel.dropAnswers();
    if (reason === 'tab') h.tab('overview').click();
    if (reason === 'vanish') { visible = false; h.select(); }
    if (reason === 'clear') h.panel.render(null, new Set());
    assert.equal(prior.signal.aborted, true, reason);
    assert.equal(cleaned, 1, reason);
    prior.onCleanup(() => cleaned++); assert.equal(cleaned, 2, reason);
    if (outcome === 'resolve') finish(sections('STALE')); else fail(Error('private stale failure'));
    await tick();
    assert.equal(old.textContent, '', reason);
    assert.ok(!h.body.textContent.includes('STALE'), reason);
    const beforeDestroy = cleaned;
    h.panel.destroy(); assert.equal(cleaned, beforeDestroy + (reason === 'model' || reason === 'answers' ? 1 : 0), reason);
  }
});

test('cleanup errors, render errors and availability errors are isolated; multi actions disabled', async () => {
  let fail = false;
  const h = setup([makeNode(1), makeNode(2)], { inspectorTabs: [tabDef({
    available: () => { if (fail) throw Error('private'); return true; },
    render: ({ onCleanup }) => { onCleanup(() => { throw Error('private'); }); throw Error('private'); },
  }), tabDef({ key: 'multi', render: () => [{ type: 'action', id: 'go', label: 'Go' }] })], onViewAction() {} });
  h.select(); h.tab('host').click(); await tick();
  assert.equal(h.body.textContent, 'Host tab failed');
  fail = true; h.select(); assert.deepEqual(h.chosen(), ['overview']);
  h.select('n1', 'n2'); h.tab('multi').click(); await tick();
  assert.equal(h.body.querySelector('.host-inspector-tab').querySelector('button').disabled, true);
});

test('same-model redraw keeps host content and focus, leaving a host tab cleans up once', async () => {
  let count = 0, clean = 0;
  const h = setup([makeNode(1)], { inspectorTabs: [tabDef({ render: ({ onCleanup }) => {
    count++; onCleanup(() => clean++); return [{ type: 'action', id: 'go', label: 'Go' }];
  } })], onViewAction() {} });
  h.select(); h.tab('host').click(); await tick();
  const button = h.body.querySelector('.host-inspector-tab').querySelector('button'); button.focus();
  h.select(); assert.equal(focused(), button); assert.equal(count, 1);
  h.tab('overview').click(); assert.equal(clean, 1);
  h.panel.destroy(); assert.equal(clean, 1);
});


test('definition snapshots and same-model availability do not depend on telemetry comparison', async () => {
  const definition = tabDef({ key: 'constructor', available: ({ model }) => model.offer === true });
  const definitions = [definition];
  const h = setup([makeNode(1)], { inspectorTabs: definitions });
  definition.label = 'mutated'; definitions.length = 0;
  h.select(); assert.deepEqual(h.offered(), []);
  h.model.offer = true; h.select();
  assert.deepEqual(h.offered(), ['overview', 'constructor']);
  assert.equal(h.tab('constructor').textContent, '<img src=x>');
  h.tab('constructor').click(); await tick();
  h.tab('constructor').focus(); h.model.offer = false; h.select();
  assert.deepEqual(h.chosen(), ['overview']); assert.equal(focused(), h.title);
});

test('non-array render results fail without exposing host data', async () => {
  for (const result of [undefined, '<script>not HTML</script>', { private: 'secret' }]) {
    const h = setup([makeNode(1)], { inspectorTabs: [tabDef({ render: () => result })] });
    h.select(); h.tab('host').click(); await tick();
    assert.equal(h.body.textContent, 'Host tab failed');
  }
});


test('equivalent replacement keeps pending run; explicit revision fences external dependencies', async () => {
  let revision = 0, context, resolve, count = 0;
  const h = setup([makeNode(1)], { inspectorTabs: [tabDef({
    revision: () => revision,
    render: c => { context = c; count++; return new Promise(yes => { resolve = yes; }); },
  })] });
  h.select(); h.tab('host').click();
  const old = context;
  for (let i = 0; i < 3; i++) h.panel.render({ ...h.model }, new Set(['n1']));
  assert.equal(old.signal.aborted, false); assert.equal(count, 1);
  resolve(sections('Current')); await tick(); assert.match(h.body.textContent, /Current/);
  revision++; h.panel.render({ ...h.model }, new Set(['n1']));
  assert.equal(old.signal.aborted, true); assert.equal(count, 2);
  h.panel.destroy();
});

test('configured unavailable tabs keep built-in DOM and update reported numbers in place', () => {
  const n = { ...makeNode(1), stats: { tokensIn: 1 } };
  const h = setup([n], { inspectorTabs: [tabDef({ available: () => false })] });
  h.select();
  const io = h.body.children[0], dl = h.body.querySelector('dl');
  h.select();
  h.panel.render({ ...h.model, nodes: new Map([['n1', { ...n, stats: { tokensIn: 2 } }]]) }, new Set(['n1']));
  assert.equal(h.body.children[0], io); assert.equal(h.body.querySelector('dl'), dl);
  assert.match(dl.textContent, /Tokens in2/);
});
