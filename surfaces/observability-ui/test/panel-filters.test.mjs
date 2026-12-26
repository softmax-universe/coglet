import assert from 'node:assert/strict';
import test from 'node:test';

// Pins the Events / Logs / Metrics filtering behavior of panel.mjs (test-only).
// Uses its own copy of the minimal DOM stub from panel.test.mjs.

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

const ev = (type, kind, ageMin, over = {}) => ({
  ts: `ts-${type}`, ageMin, kind, type, source: 'src', summary: '', payload: '', ...over,
});
const lg = (level, source, msg, fields = '', over = {}) => ({
  ts: 'ts', ageMin: 0, level, source, msg, fields, ...over,
});

function setup(telemetry) {
  const node = {
    id: 'n1', address: 'root.one', label: 'One', description: 'd', kind: 'coglet', status: 'ok',
    sessions: [], parentId: null, ioContract: null,
    telemetry: { metrics: [], events: [], logs: [], patches: [], memories: [], ...telemetry },
  };
  const model = { scope: 'test', nodes: new Map([['n1', node]]), edges: [] };
  const root = new StubNode('div');
  root.id = 'root';
  const panel = createPanel(root, {
    onClearSelection() {}, onZoomToNode() {}, onSelectSingle() {}, onToggleMulti() {}, onFocusAndSelect() {},
  });
  panel.render(model, new Set(['n1']));
  const h = { root, panel, model };
  h.rerender = () => panel.render(model, new Set(['n1']));
  h.buttons = () => root.querySelectorAll('button');
  h.button = label => h.buttons().find(b => b.textContent === label);
  // The inspector tab bar also has a "Patches" button, so event pills are looked up inside the Events section.
  h.pill = label => h.section('Events').querySelectorAll('button').find(b => b.textContent === label);
  h.section = title => root.querySelectorAll('section').find(s => s.querySelector('h3')?.textContent.startsWith(title));
  return h;
}
const eventRows = h => h.root.querySelectorAll('.event-row');
const eventTypes = h => eventRows(h).map(r => r.querySelector('.ev-type').textContent);
const eventsHeader = h => h.section('Events').querySelector('h3').textContent;
const logRows = h => h.root.querySelectorAll('.log-entry');
const logsEmpty = h => h.section('Logs').querySelector('.obs-empty');
const logInput = h => h.root.querySelector('.log-filter-input');
const typeLog = (h, v) => { const i = logInput(h); i.value = v; i.dispatch('input'); };

const allKinds = [
  ev('sig', 'signal', 1), ev('pol', 'policy', 1), ev('life', 'lifecycle', 1),
  ev('exc', 'exception', 1), ev('pat', 'patch', 1),
];

// ---- Events -----------------------------------------------------------------

test('events: filter pills are All/Signals/Exceptions/Patches and All shows every kind', () => {
  const h = setup({ events: allKinds });
  const pillLabels = h.section('Events').querySelector('.obs-pill-group').children.map(b => b.textContent);
  assert.deepEqual(pillLabels, ['All', 'Signals', 'Exceptions', 'Patches']);
  assert.deepEqual(eventTypes(h), ['sig', 'pol', 'life', 'exc', 'pat']);
  assert.equal(eventsHeader(h), 'Events (5)');
  assert.ok(h.pill('All').classList.contains('active'));
});

test('events: Signals pill admits signal, policy and lifecycle kinds', () => {
  const h = setup({ events: allKinds });
  h.pill('Signals').click();
  assert.deepEqual(eventTypes(h), ['sig', 'pol', 'life']);
  assert.equal(eventsHeader(h), 'Events (3)');
  assert.ok(h.pill('Signals').classList.contains('active'));
  assert.ok(!h.pill('All').classList.contains('active'));
});

test('events: Exceptions and Patches pills are exact-kind matches', () => {
  const h = setup({ events: allKinds });
  h.pill('Exceptions').click();
  assert.deepEqual(eventTypes(h), ['exc']);
  assert.equal(eventsHeader(h), 'Events (1)');
  h.pill('Patches').click();
  assert.deepEqual(eventTypes(h), ['pat']);
  assert.equal(eventsHeader(h), 'Events (1)');
  h.pill('All').click();
  assert.equal(eventRows(h).length, 5);
});

test('events: time-range buttons cut events by ageMin (boundary included, +1 excluded)', () => {
  const limits = { '5m': 5, '1h': 60, '6h': 360, '24h': 1440 };
  const events = [];
  for (const lim of Object.values(limits)) {
    events.push(ev(`at${lim}`, 'signal', lim), ev(`over${lim}`, 'signal', lim + 1));
  }
  const h = setup({ events });
  const rangeBtn = r => h.buttons().find(b => b.dataset.range === r);

  // Default range is 1h.
  assert.deepEqual(eventTypes(h), ['at5', 'over5', 'at60']);
  for (const [range, lim] of Object.entries(limits)) {
    rangeBtn(range).click();
    const got = eventTypes(h);
    assert.ok(got.includes(`at${lim}`), `${range}: boundary ageMin==${lim} is included`);
    assert.ok(!got.includes(`over${lim}`), `${range}: ageMin==${lim + 1} is excluded`);
    assert.equal(eventsHeader(h), `Events (${got.length})`);
  }
  rangeBtn('5m').click();
  assert.deepEqual(eventTypes(h), ['at5']);
  rangeBtn('24h').click();
  assert.equal(eventRows(h).length, 7); // everything except over1440
});

test('events: range cut-off and kind filter AND together', () => {
  const h = setup({ events: [ev('old-exc', 'exception', 90), ev('new-exc', 'exception', 2), ev('new-sig', 'signal', 2)] });
  h.pill('Exceptions').click();
  assert.deepEqual(eventTypes(h), ['new-exc']);
  h.buttons().find(b => b.dataset.range === '6h').click();
  assert.deepEqual(eventTypes(h), ['old-exc', 'new-exc']);
});

test('events: a filter with no result says "No matching events.", a node without events "No events reported."', () => {
  const h = setup({ events: [ev('sig', 'signal', 1)] });
  h.pill('Patches').click();
  assert.equal(eventsHeader(h), 'Events (0)');
  assert.equal(eventRows(h).length, 0);
  assert.equal(h.section('Events').querySelector('.obs-empty').textContent, 'No matching events.');

  const none = setup({ events: [] });
  assert.equal(none.section('Events').querySelector('.obs-empty').textContent, 'No events reported.');
  assert.equal(eventsHeader(none), 'Events (0)');
  assert.equal(none.section('Events').querySelector('button'), null, 'no filter pills');
});

const olderRow = h => h.section('Events').querySelector('.older-events');
const olderText = h => olderRow(h)?.querySelector('.obs-empty').textContent ?? null;
const olderButton = h => olderRow(h).querySelector('button');
const emptyTexts = h => h.section('Events').querySelectorAll('.obs-empty').map(n => n.textContent);

test('events: only older events than the range are counted in place of the empty text, and can be shown', () => {
  const h = setup({ events: [ev('a', 'signal', 61), ev('b', 'signal', 90), ev('c', 'signal', 400)] });
  assert.equal(eventsHeader(h), 'Events (0)');
  assert.deepEqual(emptyTexts(h), ['3 older than 1h']);
  assert.equal(olderButton(h).textContent, 'Show');
  assert.equal(olderButton(h).getAttribute('aria-label'), 'Show older events');
  olderButton(h).click();
  assert.deepEqual(eventTypes(h), ['a', 'b', 'c']);
  assert.equal(eventsHeader(h), 'Events (3)');
  assert.equal(olderText(h), '3 older than 1h');
  assert.equal(olderButton(h).getAttribute('aria-label'), 'Hide older events');
  h.rerender();
  assert.equal(eventRows(h).length, 3, 'an update keeps them shown');
  olderButton(h).click();
  assert.equal(eventRows(h).length, 0);
  assert.equal(olderText(h), '3 older than 1h');
});

test('events: events over 24h old, which no range holds, are counted and can be shown', () => {
  const h = setup({ events: [ev('a', 'signal', 1441), ev('b', 'signal', 10000)] });
  assert.equal(toolbar(h).hidden, true);
  assert.deepEqual(emptyTexts(h), ['2 older than 1h']);
  olderButton(h).click();
  assert.deepEqual(eventTypes(h), ['a', 'b']);
  h.panel.setTimeRange('24h');
  assert.deepEqual(emptyTexts(h), ['2 older than 24h'], 'another range starts without them');
  olderButton(h).click();
  assert.deepEqual(eventTypes(h), ['a', 'b']);
});

test('events: with a mix the older ones are counted under the list, for the range of the table too', () => {
  const h = setup({ events: [ev('new', 'signal', 1), ev('mid', 'signal', 30), ev('old', 'signal', 2000)] });
  h.panel.setTimeRange('5m');
  assert.deepEqual(eventTypes(h), ['new']);
  assert.equal(olderText(h), '2 older than 5m');
  const sec = h.section('Events');
  assert.equal(sec.children.at(-1), olderRow(h));
  assert.equal(sec.children.at(-2).className, 'event-list');
  olderButton(h).click();
  assert.deepEqual(eventTypes(h), ['new', 'mid', 'old']);
  h.panel.setTimeRange('24h');
  assert.deepEqual(eventTypes(h), ['new', 'mid']);
  assert.equal(olderText(h), '1 older than 24h');
  h.panel.resetState();
  h.rerender();
  assert.equal(eventRows(h).length, 2);
});

test('events: older events are counted after the kind filter, and a filter with no match offers none', () => {
  const h = setup({ events: [ev('sig', 'signal', 1), ev('old-exc', 'exception', 90), ev('old-sig', 'signal', 90)] });
  assert.equal(olderText(h), '2 older than 1h');
  h.pill('Exceptions').click();
  assert.deepEqual(emptyTexts(h), ['1 older than 1h']);
  h.pill('Patches').click();
  assert.deepEqual(emptyTexts(h), ['No matching events.']);
  assert.equal(olderRow(h), null);
  h.pill('All').click();
  olderButton(h).click();
  h.pill('Exceptions').click();
  assert.deepEqual(eventTypes(h), ['old-exc']);
});

test('events: nothing older than the range, no line about older events', () => {
  const h = setup({ events: [ev('edge', 'signal', 60)] });
  assert.equal(olderRow(h), null);
});

test('events: unknown ev.kind renders badge class "signal" but keeps its label', () => {
  const h = setup({ events: [ev('weird', 'custom-kind', 1), ev('exc', 'exception', 1)] });
  const badges = h.root.querySelectorAll('.ev-badge');
  assert.equal(badges.length, 2);
  assert.equal(badges[0].className, 'ev-badge signal');
  assert.equal(badges[0].textContent, 'custom-kind');
  assert.equal(badges[1].className, 'ev-badge exception');
  // Pin current behavior: an unknown kind is styled as a signal but is NOT admitted by the
  // Signals pill (which only matches signal/policy/lifecycle) -- and not by Exceptions either.
  h.pill('Signals').click();
  assert.deepEqual(eventTypes(h), []);
  h.pill('All').click();
  assert.deepEqual(eventTypes(h), ['weird', 'exc']);
});

test('events: summary and payload rows render only when present', () => {
  const h = setup({ events: [ev('a', 'signal', 1, { summary: 'sum', payload: '{"x":1}' }), ev('b', 'signal', 1)] });
  const rows = eventRows(h);
  assert.equal(rows[0].querySelector('.ev-summary').textContent, 'sum');
  assert.equal(rows[0].querySelector('.ev-payload').textContent, '{"x":1}');
  assert.equal(rows[1].querySelector('.ev-summary'), null);
  assert.equal(rows[1].querySelector('.ev-payload'), null);
});

test('events: with several nodes selected each row says which node has it and who sent it, with one node none does', () => {
  // As in a live console, the source is the sender: here the same surface delivers to both nodes.
  const h = setup({ events: [ev('a', 'signal', 1, { source: 'surface:x', payload: '{"x":1}' }), ev('c', 'signal', 3, { source: '' })] });
  const one = h.model.nodes.get('n1');
  h.model.nodes.set('n2', { ...one, id: 'n2', address: 'root.two', label: 'Two', telemetry: { ...one.telemetry,
    events: [ev('b', 'signal', 2, { source: 'surface:x' }), ev('d', 'signal', 4, { source: 'root.two' })] } });
  const origins = () => eventRows(h).map(r => [r.querySelector('.ev-type').textContent,
    r.querySelector('.ev-origin')?.textContent ?? null]);

  h.panel.render(h.model, new Set(['n1', 'n2']));
  assert.deepEqual(origins(), [['a', 'root.one · from surface:x'], ['b', 'root.two · from surface:x'],
    ['c', 'root.one'], ['d', 'root.two']]);
  // The payload keeps its own line.
  assert.equal(eventRows(h)[0].querySelectorAll('.ev-payload')[1].textContent, '{"x":1}');

  h.panel.render(h.model, new Set(['n1']));
  assert.deepEqual(origins(), [['a', null], ['c', null]]);
});

test('several nodes: the cap takes events and logs of both, and the panel counts what it left out', () => {
  const many = k => ({
    events: Array.from({ length: 20 }, (_, i) => ev(`n${k}-${i}`, k === 2 ? 'exception' : 'signal', 0)),
    logs: Array.from({ length: 20 }, (_, i) => lg('INFO', `n${k}`, `m${i}`)),
  });
  const h = setup(many(1));
  const one = h.model.nodes.get('n1');
  h.model.nodes.set('n2', { ...one, id: 'n2', address: 'root.two', label: 'Two', telemetry: { ...one.telemetry, ...many(2) } });
  const notes = title => h.section(title).querySelectorAll('.obs-left-out').map(n => n.textContent);
  const logsHeader = () => h.section('Logs').querySelector('h3').textContent;
  const of = (rows, prefix) => rows.filter(r => r.startsWith(prefix)).length;

  h.panel.render(h.model, new Set(['n1', 'n2']));
  assert.equal(eventsHeader(h), 'Events (20 of 40)');
  assert.deepEqual(notes('Events'), ['20 of 40 events kept, 20 left out']);
  assert.deepEqual([of(eventTypes(h), 'n1-'), of(eventTypes(h), 'n2-')], [10, 10]);
  assert.equal(logsHeader(), 'Logs (24 of 40)');
  assert.deepEqual(notes('Logs'), ['24 of 40 logs kept, 16 left out']);
  assert.deepEqual([of(logMsgs(h), '[n1]'), of(logMsgs(h), '[n2]')], [12, 12]);
  // A filter counts what it shows, and the line still says what the cap left out.
  h.pill('Exceptions').click();
  assert.equal(eventsHeader(h), 'Events (10 of 40)');
  assert.deepEqual(notes('Events'), ['20 of 40 events kept, 20 left out']);
  h.pill('All').click();

  // One node is not cut, however long its lists are.
  h.model.nodes.set('n1', { ...one, telemetry: { ...one.telemetry, events: [...many(1).events, ...many(2).events] } });
  h.panel.render(h.model, new Set(['n1']));
  assert.equal(eventsHeader(h), 'Events (40)');
  assert.equal(logsHeader(), 'Logs');
  assert.deepEqual([...notes('Events'), ...notes('Logs')], []);
});

// ---- Logs -------------------------------------------------------------------

const sampleLogs = [
  lg('INFO', 'router', 'started ok'),
  lg('DEBUG', 'router', 'tick'),
  lg('WARN', 'worker', 'Slow response', 'ms=900'),
  lg('ERROR', 'worker', 'Crashed hard', 'code=7'),
];
const logMsgs = h => logRows(h).map(r => r.children[2].textContent);

test('logs: all levels shown by default with formatted rows', () => {
  const h = setup({ logs: sampleLogs });
  assert.equal(logRows(h).length, 4);
  assert.equal(logRows(h)[2].children[2].textContent, '[worker] Slow response · ms=900');
  assert.equal(logRows(h)[0].children[2].textContent, '[router] started ok');
  assert.equal(logRows(h)[2].children[1].className, 'log-lvl-WARN');
});

test('logs: WARN only keeps WARN and ERROR, drops INFO and DEBUG, and toggles back', () => {
  const h = setup({ logs: sampleLogs });
  const btn = h.button('WARN only');
  btn.click();
  assert.deepEqual(logRows(h).map(r => r.children[1].textContent), ['WARN ', 'ERROR ']);
  assert.ok(btn.classList.contains('active'));
  btn.click();
  assert.equal(logRows(h).length, 4);
  assert.ok(!btn.classList.contains('active'));
});

test('logs: text filter is case-insensitive over "source msg fields" and trimmed', () => {
  const h = setup({ logs: sampleLogs });
  typeLog(h, 'WORKER');
  assert.equal(logRows(h).length, 2);
  typeLog(h, 'slow RESPONSE');
  assert.equal(logRows(h).length, 1);
  typeLog(h, 'CODE=7');
  assert.deepEqual(logMsgs(h), ['[worker] Crashed hard · code=7']);
  typeLog(h, '   tick   ');
  assert.deepEqual(logMsgs(h), ['[router] tick']);
  // The haystack is `${source} ${msg} ${fields}`, so a cross-field phrase matches.
  typeLog(h, 'router started');
  assert.equal(logRows(h).length, 1);
  // Level and timestamp are not searched.
  typeLog(h, 'debug');
  assert.equal(logRows(h).length, 0);
  typeLog(h, '   ');
  assert.equal(logRows(h).length, 4);
});

test('logs: WARN only and text filter AND together', () => {
  const h = setup({ logs: sampleLogs });
  h.button('WARN only').click();
  typeLog(h, 'worker');
  assert.equal(logRows(h).length, 2);
  typeLog(h, 'crashed');
  assert.deepEqual(logMsgs(h), ['[worker] Crashed hard · code=7']);
  typeLog(h, 'router'); // router rows are INFO/DEBUG only
  assert.equal(logRows(h).length, 0);
});

test('logs: a filter with no result says "No matching logs.", a node without logs "No logs reported."', () => {
  const h = setup({ logs: sampleLogs });
  typeLog(h, 'nothing-matches-this');
  assert.equal(logRows(h).length, 0);
  assert.equal(logsEmpty(h).textContent, 'No matching logs.');
  typeLog(h, '');
  assert.equal(logsEmpty(h), null);

  const none = setup({ logs: [] });
  assert.equal(logsEmpty(none).textContent, 'No logs reported.');
  assert.equal(logInput(none), null);
  assert.equal(none.button('WARN only'), undefined);
  assert.equal(none.section('Logs').querySelector('.obs-edge'), null, 'nothing to resize');
});

test('logs: state.logQuery and WARN-only survive a rerender (input value restored)', () => {
  const h = setup({ logs: sampleLogs, events: allKinds });
  h.button('WARN only').click();
  typeLog(h, 'worker');
  h.rerender();
  assert.equal(logInput(h).value, 'worker');
  assert.equal(logRows(h).length, 2);
  assert.ok(h.button('WARN only').classList.contains('active'));
  // Switching time range / event filter also rerenders; query still applies.
  h.pill('Patches').click();
  assert.equal(logInput(h).value, 'worker');
  assert.equal(logRows(h).length, 2);
});

test('logs: resetState clears the query and WARN-only filter', () => {
  const h = setup({ logs: sampleLogs });
  h.button('WARN only').click();
  typeLog(h, 'worker');
  h.panel.resetState();
  h.rerender();
  assert.equal(logInput(h).value, '');
  assert.equal(logRows(h).length, 4);
  assert.ok(!h.button('WARN only').classList.contains('active'));
});

// ---- Metrics ----------------------------------------------------------------

const metric = (key, vals, over = {}) => ({
  key, label: `${key} label`, shortLabel: key.toUpperCase(), unit: '', color: '#abcdef',
  windows: vals === null ? {} : Object.fromEntries(Object.entries(vals).map(([r, vs]) => [r, vs.map((v, i) => ({ t: `t${i}`, v }))])),
  ...over,
});
const cards = h => h.root.querySelectorAll('.metric-card');
const modeBtn = (h, m) => h.buttons().find(b => b.dataset.mview === m);
const rangeBtn = (h, r) => h.buttons().find(b => b.dataset.range === r);
const readout = h => h.root.querySelector('.graph-readout');
const seriesTabs = h => h.root.querySelector('.graph-series-tabs').children;

test('metrics: empty metric list shows "No metrics reported."', () => {
  const h = setup({ metrics: [] });
  assert.equal(h.section('Metrics').querySelector('.obs-empty').textContent, 'No metrics reported.');
  assert.equal(cards(h).length, 0);
});

test('metrics: sparkline grid has one card per metric; all-null series show "pk \u2014" and "\u2014"', () => {
  const h = setup({
    metrics: [
      metric('a', { '1h': [null, null] }),
      metric('b', { '1h': [1, 4, 2] }),
      metric('c', null), // no windows at all
    ],
  });
  assert.equal(cards(h).length, 3);
  const top = c => c.children[0].children.map(s => s.textContent);
  assert.deepEqual(top(cards(h)[0]), ['A', 'pk \u2014']);
  assert.equal(cards(h)[0].children[1].textContent, '\u2014');
  assert.deepEqual(top(cards(h)[1]), ['B', 'pk 4']);
  assert.equal(cards(h)[1].children[1].textContent, '2'); // latest finite value
  assert.deepEqual(top(cards(h)[2]), ['C', 'pk \u2014']);
  assert.equal(cards(h)[2].children[1].textContent, '\u2014');
  assert.equal(h.section('Metrics').querySelector('h3').textContent, 'Metrics (last 1H)');
});

test('metrics: clicking a card switches to graph mode with that series active', () => {
  const h = setup({ metrics: [metric('a', { '1h': [1, 2] }), metric('b', { '1h': [3, 9] })] });
  assert.equal(h.root.querySelector('.graph-panel'), null);
  cards(h)[1].click();
  assert.ok(h.root.querySelector('.graph-panel'), 'graph panel rendered');
  assert.equal(cards(h).length, 0, 'sparkline grid replaced');
  const tabs = seriesTabs(h);
  assert.deepEqual(tabs.map(t => t.textContent), ['A', 'B']);
  assert.deepEqual(tabs.map(t => t.className), ['', 'active']);
  assert.deepEqual(readout(h).children.map(c => c.textContent), ['b label', '9']);
  assert.ok(modeBtn(h, 'graph').classList.contains('active'));
  assert.ok(!modeBtn(h, 'sparklines').classList.contains('active'));

  // Back to sparklines marks the previously selected metric card.
  modeBtn(h, 'sparklines').click();
  assert.deepEqual(cards(h).map(c => c.className), ['metric-card', 'metric-card active-metric']);
});

test('metrics: graph readout says "No samples" when the active series is empty', () => {
  const h = setup({ metrics: [metric('a', { '1h': [] }), metric('b', { '1h': [null, null] })] });
  cards(h)[0].click();
  assert.equal(readout(h).children[1].textContent, 'No samples');
  seriesTabs(h)[1].click();
  assert.equal(readout(h).children[1].textContent, 'No samples');
});

test('metrics: graph mode defaults to the first series when none is selected', () => {
  const h = setup({ metrics: [metric('a', { '1h': [1, 2] }), metric('b', { '1h': [3, 9] })] });
  modeBtn(h, 'graph').click();
  assert.deepEqual(seriesTabs(h).map(t => t.className), ['active', '']);
  assert.equal(readout(h).children[0].textContent, 'a label');
});

test('metrics: series tab click changes the active series and readout', () => {
  const h = setup({ metrics: [metric('a', { '1h': [1, 2] }), metric('b', { '1h': [3, 9] })] });
  modeBtn(h, 'graph').click();
  assert.equal(readout(h).children[1].textContent, '2');
  seriesTabs(h)[1].click();
  assert.deepEqual(seriesTabs(h).map(t => t.className), ['', 'active']);
  assert.deepEqual(readout(h).children.map(c => c.textContent), ['b label', '9']);
  seriesTabs(h)[0].click();
  assert.deepEqual(readout(h).children.map(c => c.textContent), ['a label', '2']);
});

test('metrics: time-range button click re-slices windows (cards, header and graph readout)', () => {
  const h = setup({
    metrics: [metric('a', { '5m': [10, 20], '1h': [1, 2], '6h': [100, 300, 200] })],
  });
  assert.equal(cards(h)[0].children[1].textContent, '2');
  assert.ok(rangeBtn(h, '1h').classList.contains('active'));

  rangeBtn(h, '5m').click();
  assert.equal(h.section('Metrics').querySelector('h3').textContent, 'Metrics (last 5M)');
  assert.equal(cards(h)[0].children[1].textContent, '20');
  assert.deepEqual(cards(h)[0].children[0].children.map(s => s.textContent), ['A', 'pk 20']);
  assert.ok(rangeBtn(h, '5m').classList.contains('active'));
  assert.ok(!rangeBtn(h, '1h').classList.contains('active'));

  rangeBtn(h, '6h').click();
  assert.deepEqual(cards(h)[0].children[0].children.map(s => s.textContent), ['A', 'pk 300']);
  assert.equal(cards(h)[0].children[1].textContent, '200');

  // A range with no window for this metric degrades to an em-dash card.
  rangeBtn(h, '24h').click();
  assert.equal(cards(h)[0].children[1].textContent, '\u2014');

  // Graph mode re-slices too.
  modeBtn(h, 'graph').click();
  assert.equal(readout(h).children[1].textContent, 'No samples');
  rangeBtn(h, '5m').click();
  assert.equal(readout(h).children[1].textContent, '20');
});

// ---- Controls that can change nothing ----------------------------------------

const toolbar = h => h.root.querySelector('.telemetry-bar');
// The switch and the range: whether each can be seen.
const shown = h => [modeBtn(h, 'graph'), rangeBtn(h, '1h')].map(b => !toolbar(h).hidden && !b.parentNode.hidden);
const bring = (h, telemetry) => {
  const node = h.model.nodes.get('n1');
  h.model.nodes.set('n1', { ...node, telemetry: { ...node.telemetry, ...telemetry } });
  h.rerender();
};

test('controls: nothing reported, or only events that every range treats alike, leaves no metric controls', () => {
  for (const events of [[], [ev('now', 'signal', 0)], [ev('edge', 'signal', 5)], [ev('past', 'signal', 1441)]]) {
    const h = setup({ events });
    assert.deepEqual(shown(h), [false, false]);
    assert.equal(toolbar(h).hidden, true);
  }
});

test('controls: an older event shows the time range only, metrics show both', () => {
  for (const age of [6, 1440]) assert.deepEqual(shown(setup({ events: [ev('old', 'signal', age)] })), [false, true]);
  assert.deepEqual(shown(setup({ metrics: [metric('a', { '1h': [1, 2] })] })), [true, true]);
});

test('controls: an update that brings data shows them, with the filter text kept and the window of the host', () => {
  const h = setup({ logs: [lg('INFO', 'router', 'started ok')] });
  typeLog(h, 'started');
  h.panel.setTimeRange('5m'); // the table's window, set while no range is shown
  bring(h, { events: [ev('old', 'signal', 30), ev('new', 'signal', 1)] });
  assert.deepEqual(shown(h), [false, true]);
  assert.ok(rangeBtn(h, '5m').classList.contains('active'));
  assert.deepEqual(eventTypes(h), ['new']);
  assert.ok(h.pill('All'));
  assert.equal(logInput(h).value, 'started');
  bring(h, { metrics: [metric('a', { '5m': [1, 2] })] });
  assert.deepEqual(shown(h), [true, true]);
  bring(h, { metrics: [], events: [] });
  assert.deepEqual(shown(h), [false, false]);
});

test('controls: an update that brings data leaves the focus and the caret in the log filter', () => {
  const h = setup({ logs: [lg('INFO', 'router', 'started ok')] });
  typeLog(h, 'started');
  const body = h.root.querySelector('.sp-body');
  const before = Object.assign(logInput(h), { selectionStart: 2, selectionEnd: 4 });
  body.getRootNode = () => ({ activeElement: before });
  let range;
  const make = document.createElement;
  document.createElement = tag => Object.assign(make(tag), { setSelectionRange: (...a) => { range = a; } });
  try { bring(h, { events: [ev('old', 'signal', 30)] }); } finally { document.createElement = make; }
  assert.notEqual(logInput(h), before);
  assert.equal(logInput(h).focused, true);
  assert.deepEqual(range, [2, 4]);
  assert.equal(logInput(h).value, 'started');
});
