import assert from 'node:assert/strict';
import test from 'node:test';

// ---- Minimal DOM stub (just what panel.mjs needs here) ----------------------

class StubNode {
  constructor(tag) {
    Object.assign(this, { localName: tag, children: [], parentNode: null, attrs: new Map(), listeners: new Map(),
      _text: '', hidden: false, value: '', open: false, className: '', style: {}, dataset: {} });
    this.classList = { toggle() {} };
  }
  setAttribute(k, v) {
    this.attrs.set(k, String(v));
    if (k.startsWith('data-')) this.dataset[k.slice(5)] = String(v);
    if (k === 'class') this.className = String(v);
  }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  set textContent(t) { this.children = []; this._text = String(t); }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) {
    for (const it of items) {
      const node = typeof it === 'string' ? { textContent: it } : it;
      node.parentNode = this;
      this.children.push(node);
    }
  }
  appendChild(n) { this.append(n); return n; }
  replaceChildren(...items) { this.children = []; this._text = ''; this.append(...items); }
  remove() {}
  replaceWith(node) {
    node.parentNode = this.parentNode;
    this.parentNode.children[this.parentNode.children.indexOf(this)] = node;
  }
  addEventListener(type, fn) { this.listeners.set(type, fn); }
  click() { this.listeners.get('click')?.({ target: this, preventDefault() {} }); }
  focus() {}
  querySelectorAll(sel) {
    const matches = n => (sel.startsWith('.') ? n.className.split(/\s+/).includes(sel.slice(1)) : n.localName === sel);
    return this.children.flatMap(c => (c instanceof StubNode ? [...(matches(c) ? [c] : []), ...c.querySelectorAll(sel)] : []));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}
globalThis.document = {
  createElement: tag => new StubNode(tag),
  createElementNS: (ns, tag) => new StubNode(tag),
  createTextNode: t => ({ textContent: t }),
};

const { createPanel } = await import('../panel.mjs');
const { normalizeSnapshot } = await import('../model.mjs');

// ---- Helpers ----------------------------------------------------------------

const modelOf = (stats, more = {}) => normalizeSnapshot({ scope: 's', edges: [],
  root: { id: 'a', label: 'a', kind: 'coglet', status: 'running', stats, ...more } });
function show(stats, more, options) {
  const root = new StubNode('div');
  const panel = createPanel(root, { onClearSelection() {}, onZoomToNode() {} }, options);
  const body = root.querySelector('.sp-body');
  const render = (nextStats, nextMore = more) => panel.render(modelOf(nextStats, nextMore), new Set(['a']));
  render(stats);
  const lines = () => {
    const cells = body.querySelector('.sp-stats')?.querySelector('dl').children ?? [];
    return Object.fromEntries(cells.flatMap((c, i) => (i % 2 ? [] : [[c.textContent, cells[i + 1].textContent]])));
  };
  const says = text => body.textContent.includes(text);
  return { root, body, panel, render, lines, says };
}
const LOGGED = { telemetry: { logs: [{ ts: 't', ageMin: 0, level: 'INFO', source: 's', msg: 'm', fields: '' }] } };
const EVERY = {
  at: 1000, steps: 1234, failed: 0, sent: 7, busySeconds: 75.5, cpuSeconds: 3, waiting: 2, tokensIn: 1500, tokensOut: 20,
  tokensPerMin: 40, costUsd: 0.25, unpriced: 0, rssBytes: 5 * 1024 ** 2, pid: 4321, owner: '<b>ann</b>', code: '0123456789ab',
};

// ---- Tests ------------------------------------------------------------------

test('the panel lists every value a node reported, as the table writes it', () => {
  const h = show(EVERY);
  assert.deepEqual(h.lines(), {
    'Waiting events': '2', Steps: '1.2k', 'Failed steps': '0', 'Messages sent': '7', 'Time in steps': '1:15.50',
    'Processor time': '0:03.00', 'Tokens in': '1.5k', 'Tokens out': '20', 'Tokens per minute': '40',
    'Estimated cost ($)': '.250', 'Calls without a price': '0', 'Memory in use': '5.0M', PID: '4321',
    Owner: '<b>ann</b>', Code: '01234567',
  });
  assert.equal(h.body.querySelector('b'), null);
  assert.equal(h.says('No metrics reported.'), false);
});

test('a missing field has no line, and a program without steps says processor time', () => {
  assert.deepEqual(show({ at: 1000, pid: 7, busySeconds: 2, rssBytes: 2048 }).lines(),
    { 'Processor time': '0:02.00', 'Memory in use': '2.0K', PID: '7' });
});

test('a cost with calls that told no price stays marked', () => {
  const cost = stats => show(stats).lines()['Estimated cost ($)'];
  assert.equal(cost({ costUsd: 1.5, unpriced: 2 }), '1.50+');
  assert.equal(cost({ unpriced: 2 }), '?');
  assert.equal(cost({ costUsd: 0, unpriced: 2 }), '?');
  assert.equal(cost({ unpriced: 0 }), undefined);
  assert.equal(cost({ costUsd: 0 }), '0');
});

test('a node without numbers has nothing extra', () => {
  for (const stats of [undefined, {}, { at: 1000 }]) {
    const h = show(stats);
    assert.equal(h.body.querySelector('.sp-stats'), null);
    assert.equal(h.says('No metrics reported.'), true);
  }
});

test('a host that sends metrics gets no second list', () => {
  const metrics = [{ key: 'waiting', windows: { '1h': [{ t: 'now', v: 2 }] } }];
  const h = show({ waiting: 2 }, { telemetry: { metrics } });
  assert.equal(h.body.querySelector('.sp-stats'), null);
  assert.ok(h.body.querySelector('.metric-grid'));

  const cards = { cogletViews: { x: { inspectorSections: [{ type: 'metrics', items: [{ name: 'Waiting', value: 2 }] }] } } };
  for (const stats of [{ waiting: 2 }, undefined]) {
    const v = show(stats, { cogletType: 'x' }, cards);
    assert.equal(v.body.querySelector('.sp-stats'), null);
    assert.ok(v.body.querySelector('.cv-metric'));
    assert.equal(v.says('No metrics reported.'), false);
  }
});

test('an update writes changed values in place and leaves the rest of the panel alone', () => {
  const h = show({ at: 1000, steps: 5 }, LOGGED, { onSendEvent() {}, allowFreeformEvents: true });
  const filter = h.body.querySelector('.log-filter-input');
  assert.ok(filter);
  const drawer = h.root.querySelector('.send-event');
  const steps = h.body.querySelector('dd');
  drawer.open = true;
  h.render({ at: 2000, steps: 6 });
  assert.deepEqual(h.lines(), { Steps: '6' });
  assert.equal(h.body.querySelector('dd'), steps);
  // A value that appears, and one that goes.
  h.render({ at: 3000, steps: 6, waiting: 1 });
  assert.deepEqual(h.lines(), { 'Waiting events': '1', Steps: '6' });
  h.render({ at: 4000, waiting: 0 });
  assert.deepEqual(h.lines(), { 'Waiting events': '0' });
  // Also when all of them go and come back.
  h.render(undefined);
  assert.equal(h.body.querySelector('.sp-stats'), null);
  assert.equal(h.says('No metrics reported.'), true);
  h.render({ at: 5000, waiting: 4 });
  assert.deepEqual(h.lines(), { 'Waiting events': '4' });
  assert.equal(h.says('No metrics reported.'), false);
  assert.equal(h.body.querySelector('.log-filter-input'), filter);
  assert.equal(h.root.querySelector('.send-event'), drawer);
  assert.equal(drawer.open, true);
});

test('the list comes and goes with the numbers', () => {
  const h = show(undefined);
  h.render({ waiting: 3 });
  assert.deepEqual(h.lines(), { 'Waiting events': '3' });
  assert.equal(h.says('No metrics reported.'), false);
  h.render(undefined);
  assert.equal(h.body.querySelector('.sp-stats'), null);
  assert.equal(h.says('No metrics reported.'), true);
});

// ---- Several selected nodes --------------------------------------------------

const twoOf = (first, second, more = {}) => modelOf(first, { ...more, children: [{ id: 'b', label: 'b', stats: second, ...more }] });
const listsOf = body => (body.querySelector('.sp-stats')?.querySelectorAll('dl') ?? []).map(dl => Object.fromEntries(
  dl.children.flatMap((c, i) => (i % 2 ? [] : [[c.textContent, dl.children[i + 1].textContent]]))));
const namesOf = body => (body.querySelector('.sp-stats')?.querySelectorAll('h4') ?? []).map(h => h.textContent);

test('several selected nodes list their numbers apart, and updates write them in place', () => {
  const h = show(undefined);
  const both = new Set(['a', 'b']);
  const render = (first, second) => h.panel.render(twoOf(first, second, LOGGED), both);
  render({ at: 1000, steps: 5, pid: 7, unpriced: 1, costUsd: 2 }, { at: 1000, pid: 8 });
  const model = twoOf({}, {});
  assert.deepEqual(namesOf(h.body), ['a', 'b'].map(id => model.nodes.get(id).address));
  // What one node lacks has no line there: no 0, and no sum.
  assert.deepEqual(listsOf(h.body), [
    { Steps: '5', 'Estimated cost ($)': '2.00+', 'Calls without a price': '1', PID: '7' }, { PID: '8' }]);
  assert.equal(h.says('No metrics reported.'), false);

  const filter = h.body.querySelector('.log-filter-input');
  assert.ok(filter);
  const steps = h.body.querySelector('.sp-stats').querySelector('dd');
  render({ at: 2000, steps: 6, pid: 7, unpriced: 1, costUsd: 2 }, { at: 2000, pid: 8, waiting: 3 });
  assert.equal(h.body.querySelector('.sp-stats').querySelector('dd'), steps);
  assert.equal(steps.textContent, '6');
  assert.deepEqual(listsOf(h.body)[1], { 'Waiting events': '3', PID: '8' });
  render({ at: 3000, steps: 6 }, undefined);
  assert.deepEqual(listsOf(h.body), [{ Steps: '6' }, { Numbers: 'none reported' }]);
  render(undefined, undefined);
  assert.equal(h.body.querySelector('.sp-stats'), null);
  assert.equal(h.says('No metrics reported.'), true);
  render(undefined, { waiting: 4 });
  assert.deepEqual(listsOf(h.body), [{ Numbers: 'none reported' }, { 'Waiting events': '4' }]);
  assert.equal(h.says('No metrics reported.'), false);
  assert.equal(h.body.querySelector('.log-filter-input'), filter);
});

test('several nodes of a host that sends metrics get no lists', () => {
  const metrics = [{ key: 'waiting', windows: { '1h': [{ t: 'now', v: 2 }] } }];
  const h = show(undefined);
  h.panel.render(twoOf({ waiting: 1 }, { waiting: 2 }, { telemetry: { metrics } }), new Set(['a', 'b']));
  assert.equal(h.body.querySelector('.sp-stats'), null);
  assert.ok(h.body.querySelector('.metric-grid'));
});
