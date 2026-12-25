import assert from 'node:assert/strict';
import test from 'node:test';

// ---- Minimal DOM stub (just enough surface for panel.mjs) -------------------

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
  removeAttribute(k) { this.attrs.delete(k); }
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
  showModal() { this.open = true; this.showCount = (this.showCount || 0) + 1; }
  close() { this.open = false; this.closeCount = (this.closeCount || 0) + 1; }
}

globalThis.document = {
  createElement: tag => (tag === 'dialog' ? new StubDialog(tag) : new StubNode(tag)),
  createElementNS: (ns, tag) => new StubNode(tag, ns),
  createTextNode: t => new StubText(t),
};

const { createPanel, renderDescriptors } = await import('../panel.mjs');

// ---- Helpers ----------------------------------------------------------------

function makeNode(i, over = {}) {
  return {
    id: `n${i}`, address: `root.coglet${i}`, label: `Coglet ${i}`, description: `desc ${i}`,
    kind: 'coglet', status: 'ok', sessions: [], parentId: null,
    telemetry: { metrics: [], events: [], logs: [], patches: [], memories: [] },
    ioContract: null,
    ...over,
  };
}
function makeModel(nodes) {
  return { scope: 'test', nodes: new Map(nodes.map(n => [n.id, n])), edges: [] };
}
function makePanel(nodes) {
  const root = new StubNode('div');
  root.id = 'root';
  const calls = { focus: [], clear: 0 };
  const callbacks = {
    onClearSelection: () => { calls.clear++; },
    onZoomToNode() {}, onSelectSingle() {}, onToggleMulti() {},
    onFocusAndSelect: id => calls.focus.push(id),
  };
  const panel = createPanel(root, callbacks);
  const dlg = root.querySelector('dialog');
  const input = dlg.querySelector('input');
  const results = dlg.querySelector('.obs-search-results');
  const model = makeModel(nodes);
  const items = () => results.querySelectorAll('.obs-search-item');
  const type = value => { input.value = value; input.dispatch('input'); };
  return { root, panel, dlg, input, results, model, calls, items, type };
}
const labelsOf = items => items.map(b => b.children[0].textContent);

// ---- Search -----------------------------------------------------------------

test('openSearch shows the dialog, clears the input and lists all nodes', () => {
  const h = makePanel([makeNode(1), makeNode(2), makeNode(3)]);
  h.input.value = 'stale';
  h.panel.openSearch(h.model);
  assert.equal(h.dlg.open, true);
  assert.equal(h.input.value, '');
  assert.equal(h.input.focused, true);
  assert.deepEqual(labelsOf(h.items()), ['Coglet 1', 'Coglet 2', 'Coglet 3']);
  // Each row shows label + address
  assert.equal(h.items()[0].children[1].textContent, 'root.coglet1');
});

test('openSearch does not re-show an already open dialog', () => {
  const h = makePanel([makeNode(1)]);
  h.panel.openSearch(h.model);
  h.panel.openSearch(h.model);
  assert.equal(h.dlg.showCount, 1);
});

test('the panel says below the name what the coglet is for, or that nobody stated it', () => {
  const shown = (over) => {
    const h = makePanel([makeNode(1, over)]);
    h.panel.render(h.model, new Set(['n1']));
    return ['.sp-role', '.sp-sub'].map(c => h.root.querySelector(c)).map(e => (e.hidden ? null : e.textContent));
  };
  assert.deepEqual(shown({ role: 'Fixes tests' }), ['Fixes tests', 'desc 1']);
  assert.deepEqual(shown({ role: 'Fixes tests', description: '' }), ['Fixes tests', null]);
  assert.deepEqual(shown({ role: '' }), ['No role stated', 'desc 1']);
  assert.deepEqual(shown({ description: '', subtitle: 'pid 7' }), [null, 'pid 7']);
});

const lineOf = (h, sel) => { const e = h.root.querySelector(sel); return e.hidden ? null : e.textContent; };
const headOf = h => ['.sp-role', '.sp-sub', '.sp-state'].map(sel => lineOf(h, sel));

test('the panel shows the subtitle on its own line besides the description and the role, once', () => {
  const shown = (over) => {
    const h = makePanel([makeNode(1, over)]);
    h.panel.render(h.model, new Set(['n1']));
    return headOf(h);
  };
  assert.deepEqual(shown({ subtitle: 'offline' }), [null, 'desc 1', 'offline']);
  assert.deepEqual(shown({ role: 'Fixes tests', description: '', subtitle: 'last seen running' }),
    ['Fixes tests', null, 'last seen running']);
  assert.deepEqual(shown({ role: 'Fixes tests', subtitle: 'connecting' }), ['Fixes tests', 'desc 1', 'connecting']);
  assert.deepEqual(shown({ subtitle: 'desc 1' }), [null, 'desc 1', null]);
  assert.deepEqual(shown({ role: 'Voice', subtitle: 'Voice' }), ['Voice', 'desc 1', null]);
  assert.deepEqual(shown({ description: '', subtitle: 'pid 7' }), [null, 'pid 7', null]);
  assert.deepEqual(shown({ subtitle: '' }), [null, 'desc 1', null]);
});

test('the subtitle line follows updates and selections', () => {
  const h = makePanel([makeNode(1, { subtitle: 'connecting' }), makeNode(2)]);
  const select = (...ids) => h.panel.render(h.model, new Set(ids));
  select('n1');
  assert.equal(lineOf(h, '.sp-state'), 'connecting');
  h.model.nodes.get('n1').subtitle = 'offline';
  select('n1');
  assert.equal(lineOf(h, '.sp-state'), 'offline');
  select('n1', 'n2');
  assert.equal(lineOf(h, '.sp-state'), null);
  select('n2');
  assert.equal(lineOf(h, '.sp-state'), null);
});

test('Connected Peers lists every peer that it counts', () => {
  const h = makePanel(Array.from({ length: 13 }, (_, i) => makeNode(i + 1)));
  h.model.edges = Array.from({ length: 12 }, (_, i) => (i % 2
    ? { source: 'n1', target: `n${i + 2}` } : { source: `n${i + 2}`, target: 'n1' }));
  h.panel.render(h.model, new Set(['n1']));
  assert.ok(h.root.textContent.includes('Connected Peers (12)'));
  assert.deepEqual(h.root.querySelectorAll('.peer-row').map(row => row.children[0].textContent),
    Array.from({ length: 12 }, (_, i) => `root.coglet${i + 2}`));
});

test('search matches address, label and description case-insensitively', () => {
  const h = makePanel([
    makeNode(1, { address: 'Alpha.Router', label: 'Dispatcher', description: 'routes things' }),
    makeNode(2, { address: 'beta.worker', label: 'Crunch', description: 'Heavy LIFTING' }),
    makeNode(3, { address: 'gamma.misc', label: 'WIDGET', description: 'nothing' }),
  ]);
  h.panel.openSearch(h.model);

  h.type('ALPHA.router');
  assert.deepEqual(labelsOf(h.items()), ['Dispatcher']);

  h.type('crunch');
  assert.deepEqual(labelsOf(h.items()), ['Crunch']);

  h.type('widget');
  assert.deepEqual(labelsOf(h.items()), ['WIDGET']);

  h.type('heavy lifting');
  assert.deepEqual(labelsOf(h.items()), ['Crunch']);

  h.type('no-such-thing');
  assert.equal(h.items().length, 0);
});

test('search trims the query and treats whitespace-only as match-all', () => {
  const h = makePanel([makeNode(1), makeNode(2)]);
  h.panel.openSearch(h.model);
  h.type('   coglet2  ');
  assert.deepEqual(labelsOf(h.items()), ['Coglet 2']);
  h.type('   ');
  assert.equal(h.items().length, 2);
});

test('search results are capped at 20', () => {
  const nodes = Array.from({ length: 35 }, (_, i) => makeNode(i + 1));
  const h = makePanel(nodes);
  h.panel.openSearch(h.model);
  assert.equal(h.items().length, 20);
  assert.equal(h.items()[19].children[0].textContent, 'Coglet 20');
  h.type('coglet');
  assert.equal(h.items().length, 20);
  // Filtered set smaller than the cap is not padded
  h.type('coglet3');
  assert.deepEqual(labelsOf(h.items()), ['Coglet 3', 'Coglet 30', 'Coglet 31', 'Coglet 32', 'Coglet 33', 'Coglet 34', 'Coglet 35']);
});

test('Enter activates the first hit: closes dialog and calls onFocusAndSelect', () => {
  const h = makePanel([makeNode(1), makeNode(2), makeNode(3)]);
  h.panel.openSearch(h.model);
  h.type('coglet2');
  h.input.dispatch('keydown', { key: 'Enter' });
  assert.deepEqual(h.calls.focus, ['n2']);
  assert.equal(h.dlg.open, false);
});

test('Enter picks the first of multiple hits; other keys do nothing', () => {
  const h = makePanel([makeNode(1), makeNode(2), makeNode(3)]);
  h.panel.openSearch(h.model);
  h.input.dispatch('keydown', { key: 'ArrowLeft' });
  h.input.dispatch('keydown', { key: 'a' });
  assert.deepEqual(h.calls.focus, []);
  assert.equal(h.dlg.open, true);
  h.input.dispatch('keydown', { key: 'Enter' });
  assert.deepEqual(h.calls.focus, ['n1']);
});

const many = n => Array.from({ length: n }, (_, i) => makeNode(i + 1));
const noteOf = h => h.dlg.querySelector('.obs-search-note').textContent;
const press = (h, key, more = {}) => h.input.dispatch('keydown', { key, ...more });
/** Which rows say they are selected, after checking that the field points to the same one. */
function markedRows(h) {
  const rows = h.items().flatMap((b, i) => (b.getAttribute('aria-selected') === 'true' ? [i] : []));
  assert.equal(h.input.getAttribute('aria-activedescendant'), rows.length ? h.items()[rows[0]].getAttribute('id') : null);
  return rows;
}

test('25 matches show 20 rows and say how many there are', () => {
  const h = makePanel(many(25));
  h.panel.openSearch(h.model);
  assert.equal(h.items().length, 20);
  assert.equal(noteOf(h), '20 of 25 matches: type more to narrow');
  h.type('coglet2'); // 2 and 20 to 25
  assert.equal(h.items().length, 7);
  assert.equal(noteOf(h), '');
});

test('exactly 20 matches need no count line', () => {
  const h = makePanel(many(20));
  h.panel.openSearch(h.model);
  assert.equal(h.items().length, 20);
  assert.equal(noteOf(h), '');
});

test('no match says so and leaves nothing marked', () => {
  const h = makePanel(many(3));
  h.panel.openSearch(h.model);
  h.type('zzz');
  assert.equal(h.items().length, 0);
  assert.equal(noteOf(h), 'No matches');
  assert.equal(h.input.getAttribute('aria-expanded'), 'false');
  press(h, 'ArrowDown');
  press(h, 'ArrowUp');
  assert.deepEqual(markedRows(h), []);
  h.type('');
  assert.equal(noteOf(h), '');
  assert.equal(h.input.getAttribute('aria-expanded'), 'true');
  assert.deepEqual(markedRows(h), [0]);
});

test('two ArrowDown presses then Enter open the third result', () => {
  const h = makePanel(many(5));
  h.panel.openSearch(h.model);
  press(h, 'ArrowDown');
  press(h, 'ArrowDown');
  assert.deepEqual(markedRows(h), [2]);
  press(h, 'Enter');
  assert.deepEqual(h.calls.focus, ['n3']);
  assert.equal(h.dlg.open, false);
});

test('the mark stops at both ends and leaves modified arrows to the field', () => {
  const h = makePanel(many(25));
  h.panel.openSearch(h.model);
  press(h, 'ArrowUp');
  assert.deepEqual(markedRows(h), [0]);
  for (let i = 0; i < 30; i++) press(h, 'ArrowDown');
  assert.deepEqual(markedRows(h), [19]);
  press(h, 'ArrowUp');
  assert.deepEqual(markedRows(h), [18]);
  press(h, 'ArrowUp', { shiftKey: true });
  assert.deepEqual(markedRows(h), [18]);
});

test('the mark goes along with a row that gets the focus', () => {
  const h = makePanel(many(5));
  h.panel.openSearch(h.model);
  h.items()[3].dispatch('focus');
  assert.deepEqual(markedRows(h), [3]);
});

test('typing and reopening mark the first result again', () => {
  const h = makePanel(many(5));
  h.panel.openSearch(h.model);
  press(h, 'ArrowDown');
  h.type('coglet');
  assert.deepEqual(markedRows(h), [0]);
  press(h, 'ArrowDown');
  h.panel.closeSearch();
  h.panel.openSearch(h.model);
  assert.deepEqual(markedRows(h), [0]);
});

test('Enter with no results is a no-op', () => {
  const h = makePanel([makeNode(1)]);
  h.panel.openSearch(h.model);
  h.type('zzz');
  h.input.dispatch('keydown', { key: 'Enter' });
  assert.deepEqual(h.calls.focus, []);
  assert.equal(h.dlg.open, true);
});

test('clicking a result closes the dialog and calls onFocusAndSelect with that id', () => {
  const h = makePanel([makeNode(1), makeNode(2), makeNode(3)]);
  h.panel.openSearch(h.model);
  h.items()[2].click();
  assert.deepEqual(h.calls.focus, ['n3']);
  assert.equal(h.dlg.open, false);
  assert.equal(h.dlg.closeCount, 1);
});

test('closeSearch closes only an open dialog', () => {
  const h = makePanel([makeNode(1)]);
  h.panel.closeSearch();
  assert.equal(h.dlg.closeCount, undefined);
  h.panel.openSearch(h.model);
  h.panel.closeSearch();
  assert.equal(h.dlg.open, false);
  assert.equal(h.dlg.closeCount, 1);
});

test('reopening search resets the previous query and results', () => {
  const h = makePanel([makeNode(1), makeNode(2)]);
  h.panel.openSearch(h.model);
  h.type('coglet1');
  assert.equal(h.items().length, 1);
  h.panel.closeSearch();
  h.panel.openSearch(h.model);
  assert.equal(h.input.value, '');
  assert.equal(h.items().length, 2);
});

test('typing before any model is supplied renders no results', () => {
  const h = makePanel([makeNode(1)]);
  h.type('coglet');
  assert.equal(h.items().length, 0);
});

// ---- Sparkline / interactive graph path building ----------------------------

const svgIn = (node, cls) => [...node.walk()].find(n => n.localName === 'svg' && (!cls || n.className === cls || n.getAttribute('class') === cls));
const pathD = svg => svg.querySelector('path')?.getAttribute('d');

function sparkFromDescriptor(values) {
  const wrap = renderDescriptors([{ type: 'sparkline', values, color: '#112233' }], makeNode(1));
  return svgIn(wrap, 'spark');
}

test('sparkline: fewer than 2 finite points yields an empty svg (no path)', () => {
  for (const values of [[], [5], [null, 5, null], [NaN, Infinity, 7], ['a', 'b']]) {
    const svg = sparkFromDescriptor(values);
    assert.ok(svg, `svg rendered for ${JSON.stringify(values)}`);
    assert.equal(svg.getAttribute('viewBox'), '0 0 120 26');
    assert.equal(svg.querySelector('path'), null, `no path for ${JSON.stringify(values)}`);
  }
});

test('sparkline: contiguous points make one M followed by L segments', () => {
  const svg = sparkFromDescriptor([0, 5, 10]);
  const d = pathD(svg);
  // x spans 1..119; y: lo -> 24, hi -> 4
  assert.equal(d, 'M1.0 24.0L60.0 14.0L119.0 4.0');
  assert.equal(svg.querySelector('path').getAttribute('stroke'), '#112233');
  assert.equal(svg.querySelector('path').getAttribute('fill'), 'none');
});

test('sparkline: null gaps break the path with a new M', () => {
  const svg = sparkFromDescriptor([0, 10, null, 0, 10]);
  const d = pathD(svg);
  const cmds = d.match(/[ML]/g);
  assert.deepEqual(cmds, ['M', 'L', 'M', 'L']);
  assert.equal(d, 'M1.0 24.0L30.5 4.0M89.5 24.0L119.0 4.0');
});

test('sparkline: leading and trailing nulls do not emit stray commands', () => {
  const d = pathD(sparkFromDescriptor([null, 1, 2, null]));
  assert.deepEqual(d.match(/[ML]/g), ['M', 'L']);
  assert.ok(d.startsWith('M'));
});

test('sparkline: a gap between isolated points yields two M and no L', () => {
  const d = pathD(sparkFromDescriptor([1, null, 3]));
  assert.deepEqual(d.match(/[ML]/g), ['M', 'M']);
});

test('sparkline: flat series uses span fallback of 1 (no NaN, constant y)', () => {
  const d = pathD(sparkFromDescriptor([7, 7, 7]));
  assert.ok(!d.includes('NaN'));
  assert.equal(d, 'M1.0 24.0L60.0 24.0L119.0 24.0');
});

// Metric helpers to drive the panel's sparkline grid and the interactive graph
function metric(key, pts, over = {}) {
  return { key, label: `${key} label`, shortLabel: key, unit: '', color: '#abcdef', windows: { '1h': pts.map((v, i) => ({ t: `t${i}`, v })) }, ...over };
}
function renderWithMetrics(metrics) {
  const h = makePanel([makeNode(1, { telemetry: { metrics, events: [], logs: [], patches: [], memories: [] } })]);
  h.panel.render(h.model, new Set(['n1']));
  return h;
}
const modeBtn = (h, mode) => h.root.querySelectorAll('button').find(b => b.dataset.mview === mode);

test('panel sparkline grid builds one svg per metric card from the selected range', () => {
  const h = renderWithMetrics([metric('a', [0, 5, 10]), metric('b', [1])]);
  const cards = h.root.querySelectorAll('.metric-card');
  assert.equal(cards.length, 2);
  const svgA = cards[0].querySelector('svg');
  const svgB = cards[1].querySelector('svg');
  assert.equal(pathD(svgA), 'M1.0 24.0L60.0 14.0L119.0 4.0');
  assert.equal(svgB.querySelector('path'), null); // single point -> empty svg
});

function graphSvg(h) {
  return h.root.querySelector('.graph-svg-wrap').querySelector('svg');
}

test('interactive graph: <2 finite points yields an empty svg with no path or crosshair', () => {
  for (const vals of [[], [3], [null, 3, null]]) {
    const h = renderWithMetrics([metric('a', vals)]);
    modeBtn(h, 'graph').click();
    const svg = graphSvg(h);
    assert.equal(svg.getAttribute('viewBox'), '0 0 340 132');
    assert.equal(svg.querySelector('path'), null);
    assert.equal(svg.querySelector('line'), null);
    assert.equal(svg.querySelector('circle'), null);
    assert.equal(svg.listeners.size, 0);
  }
});

test('interactive graph: contiguous series builds M then L with graph geometry', () => {
  const h = renderWithMetrics([metric('a', [0, 5, 10])]);
  modeBtn(h, 'graph').click();
  const svg = graphSvg(h);
  // x: 12..328, y: 116 (lo) .. 20 (hi)
  assert.equal(pathD(svg), 'M12.0 116.0L170.0 68.0L328.0 20.0');
  assert.equal(svg.querySelector('path').getAttribute('stroke'), '#abcdef');
});

test('interactive graph: null gaps break the path with M', () => {
  const h = renderWithMetrics([metric('a', [0, 10, null, 0, 10])]);
  modeBtn(h, 'graph').click();
  const d = pathD(graphSvg(h));
  assert.deepEqual(d.match(/[ML]/g), ['M', 'L', 'M', 'L']);
  assert.ok(!d.includes('NaN'));
});

test('interactive graph: flat series uses span fallback of 1', () => {
  const h = renderWithMetrics([metric('a', [4, 4, 4])]);
  modeBtn(h, 'graph').click();
  const d = pathD(graphSvg(h));
  assert.equal(d, 'M12.0 116.0L170.0 116.0L328.0 116.0');
});

test('interactive graph: hover reports the point, null gap hides crosshair, leave restores latest', () => {
  const h = renderWithMetrics([metric('a', [0, null, 10])]);
  modeBtn(h, 'graph').click();
  const svg = graphSvg(h);
  const readout = h.root.querySelector('.graph-readout');
  const rVal = readout.children[1];
  assert.equal(rVal.textContent, '10'); // latest finite sample
  const cross = svg.querySelector('line'), dot = svg.querySelector('circle');
  assert.equal(cross.getAttribute('display'), 'none');

  svg.dispatch('pointermove', { clientX: 100 }); // idx 2 -> last point
  assert.equal(rVal.textContent, 't2 · 10');
  assert.equal(cross.getAttribute('display'), '');
  assert.equal(dot.getAttribute('cx'), '328');

  svg.dispatch('pointermove', { clientX: 50 }); // idx 1 -> null gap
  assert.equal(cross.getAttribute('display'), 'none');
  assert.equal(dot.getAttribute('display'), 'none');
  assert.equal(rVal.textContent, '10');

  svg.dispatch('pointermove', { clientX: 0 });
  assert.equal(rVal.textContent, 't0 · 0');
  svg.dispatch('pointerleave');
  assert.equal(cross.getAttribute('display'), 'none');
  assert.equal(rVal.textContent, '10');
});

// ---- Failed inside ----------------------------------------------------------

const { normalizeSnapshot } = await import('../model.mjs');

/** A panel over a real model: the root holds `children`, and the root is what is selected. */
function failedPanel(children, telemetry) {
  const h = makePanel([]);
  const model = normalizeSnapshot({ scope: 'test', root: { id: 'top', label: 'Top', status: 'healthy', children, telemetry } });
  const select = (...ids) => h.panel.render(model, new Set(ids.length ? ids : ['top']));
  const section = () => h.root.querySelector('.failed-inside');
  const entries = () => section().querySelectorAll('button')
    .map(b => b.children.filter(c => c.localName === 'span').map(c => c.textContent));
  return { ...h, model, select, section, entries };
}
const child = (id, status, over = {}) => ({ id, label: id, status, ...over });

test('Failed inside lists every failed descendant with its address and reported reason', () => {
  const h = failedPanel([
    child('group', 'healthy', { children: [
      child('a', 'error', { note: 'exit 1', subtitle: 'stopped' }),
      child('b', 'faulted', { subtitle: 'lost its lease' }),
    ] }),
    child('c', 'degraded'),
    child('d', 'healthy', { note: 'fine' }),
  ]);
  h.select();
  assert.equal(h.section().querySelector('h3').textContent, 'Failed inside (3)');
  assert.deepEqual(h.entries(), [
    ['Top.group.a', 'exit 1'], ['Top.group.b', 'lost its lease'], ['Top.c'],
  ]);
  assert.equal(h.root.querySelector('.sp-body').children[0], h.section());
  assert.equal(h.section().querySelector('.obs-empty'), null);
  h.section().querySelectorAll('button')[1].click();
  assert.deepEqual(h.calls.focus, ['b']);
});

test('Failed inside is absent with nothing failed below, on a multi-selection and on other tabs', () => {
  // The empty patch history offers the other tab.
  const h = failedPanel([child('a', 'error'), child('b', 'healthy')], { patches: [] });
  h.select('a'); // its own failure is not inside it
  assert.equal(h.section(), null);
  h.select('b');
  assert.equal(h.section(), null);
  h.select('top', 'b');
  assert.equal(h.section(), null);
  h.select();
  assert.ok(h.section());
  h.root.querySelectorAll('button').find(b => b.dataset.tab === 'patches').click();
  assert.equal(h.section(), null);
});

test('a long Failed inside list is capped and says how many more there are', () => {
  const h = failedPanel(Array.from({ length: 11 }, (_, i) => child(`n${i}`, 'error')));
  h.select();
  assert.equal(h.entries().length, 8);
  assert.equal(h.section().querySelector('h3').textContent, 'Failed inside (11)');
  assert.equal(h.section().querySelector('.obs-empty').textContent, '3 more not listed');
  h.model.nodes.get('n10').status = 'healthy'; // one that is not listed
  h.select();
  assert.equal(h.section().querySelector('.obs-empty').textContent, '2 more not listed');
});

test('Failed inside follows a descendant\'s status and reason, and unchanged updates leave it alone', () => {
  const h = failedPanel([child('group', 'healthy', { children: [child('a', 'healthy', { subtitle: 'idle' })] })]);
  const a = h.model.nodes.get('a');
  h.select();
  assert.equal(h.section(), null);
  a.status = 'error';
  h.select();
  assert.deepEqual(h.entries(), [['Top.group.a', 'idle']]);
  const drawn = h.section();
  h.select();
  assert.equal(h.section(), drawn);
  a.status = 'faulted';
  h.select();
  assert.notEqual(h.section(), drawn);
  a.note = 'out of memory';
  h.select();
  assert.deepEqual(h.entries(), [['Top.group.a', 'out of memory']]);
  a.note = null;
  a.subtitle = 'restarting';
  h.select();
  assert.deepEqual(h.entries(), [['Top.group.a', 'restarting']]);
  a.status = 'healthy';
  h.select();
  assert.equal(h.section(), null);
});
