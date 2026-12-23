import assert from 'node:assert/strict';
import test from 'node:test';
import { createDemoSnapshot, demoCogletViews } from '../demo-fixture.mjs';
import { normalizeSnapshot } from '../model.mjs';
import { createTree } from '../tree.mjs';

/** Minimal DOM stub: just enough surface for createTree (text-only, no HTML parsing). */
class StubElement {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.children = [];
    this.parent = null;
    this.attrs = {};
    this.dataset = {};
    this.listeners = {};
    this.className = '';
    this.hidden = false;
    this.title = '';
    this.type = '';
    this._text = '';
  }
  set textContent(v) { this._text = String(v); this.children = []; }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  append(...kids) { for (const k of kids) { k.parent = this; this.children.push(k); } }
  replaceChildren(...kids) { for (const c of this.children) c.parent = null; this.children = []; this.append(...kids); }
  remove() { if (this.parent) { this.parent.children = this.parent.children.filter(c => c !== this); this.parent = null; } }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  dispatch(type, event = {}) { for (const fn of this.listeners[type] || []) fn(event); }
  walk(fn) { fn(this); for (const c of this.children) c.walk(fn); }
  find(pred) { const out = []; this.walk(n => { if (pred(n)) out.push(n); }); return out; }
}

function withDom(fn) {
  const prev = globalThis.document;
  globalThis.document = { createElement: tag => new StubElement(tag) };
  try { return fn(); } finally {
    if (prev === undefined) delete globalThis.document; else globalThis.document = prev;
  }
}

const rows = pane => pane.find(n => n.className === 'obs-tree-row');

test('createTree mounts a hidden labelled pane and render(null) clears it', () => withDom(() => {
  const host = new StubElement('div');
  const tree = createTree(host, () => {});
  assert.equal(tree.element.tagName, 'SECTION');
  assert.equal(tree.element.className, 'obs-tree');
  assert.equal(tree.element.attrs['aria-label'], 'Tree View');
  assert.equal(tree.element.hidden, true);
  assert.deepEqual(host.children, [tree.element]);

  tree.render(normalizeSnapshot(createDemoSnapshot()));
  assert.ok(tree.element.children.length > 0);
  tree.render(null);
  assert.equal(tree.element.children.length, 0);
}));

test('render() order is root subtree, then externals, then substrates (depth-first children)', () => withDom(() => {
  const model = normalizeSnapshot(createDemoSnapshot());
  const tree = createTree(new StubElement('div'), () => {});
  tree.render(model);

  const topIds = tree.element.children.map(branch => branch.children[0].dataset.nodeId);
  assert.deepEqual(topIds, [model.rootId, ...model.externals, ...model.substrates]);
  assert.deepEqual(topIds, ['acme', 'ext.cli', 'ext.patch', 'sub.pool', 'sub.llm']);

  // Every node is rendered exactly once, in depth-first pre-order.
  const expected = [];
  const visit = id => { expected.push(id); for (const k of model.childrenMap.get(id) || []) visit(k); };
  for (const id of topIds) visit(id);
  const rendered = rows(tree.element).map(r => r.dataset.nodeId);
  assert.deepEqual(rendered, expected);
  assert.equal(rendered.length, model.nodes.size);

  // Children are nested inside an obs-tree-children container only when present.
  const alpha = rows(tree.element).find(r => r.dataset.nodeId === 'alpha');
  assert.equal(alpha.parent.children[1].className, 'obs-tree-children');
  const cli = rows(tree.element).find(r => r.dataset.nodeId === 'ext.cli');
  assert.equal(cli.parent.children.length, 1);
}));

test('rows carry text-only `label · kind · status`, data-node-id and title=address', () => withDom(() => {
  const model = normalizeSnapshot(createDemoSnapshot());
  const tree = createTree(new StubElement('div'), () => {});
  tree.render(model);
  for (const row of rows(tree.element)) {
    const n = model.nodes.get(row.dataset.nodeId);
    assert.ok(n, `unknown node ${row.dataset.nodeId}`);
    assert.equal(row.tagName, 'BUTTON');
    assert.equal(row.type, 'button');
    assert.equal(row.textContent, `${n.label} · ${n.kind} · ${n.status}`);
    assert.equal(row.title, n.address);
  }
  const exec = rows(tree.element).find(r => r.dataset.nodeId === 'alpha.exec');
  assert.equal(exec.title, 'Acme.Alpha.Control.Executive');
  assert.equal(exec.textContent, 'Executive · coglet · healthy');
}));

test('<script> labels stay inert text: no element is created from data', () => withDom(() => {
  const raw = createDemoSnapshot();
  const evil = '<script>alert(1)</script>';
  raw.root.label = evil;
  raw.root.segment = 'Evil';
  raw.externals[0].label = '<img src=x onerror=alert(1)>';
  const model = normalizeSnapshot(raw);
  const tree = createTree(new StubElement('div'), () => {});
  tree.render(model);

  const rootRow = rows(tree.element).find(r => r.dataset.nodeId === 'acme');
  assert.equal(rootRow.textContent, `${evil} · cogent · healthy`);
  assert.equal(rootRow.children.length, 0);
  const extRow = rows(tree.element).find(r => r.dataset.nodeId === 'ext.cli');
  assert.equal(extRow.textContent, '<img src=x onerror=alert(1)> · external · healthy');

  const tags = new Set();
  tree.element.walk(n => tags.add(n.tagName));
  assert.deepEqual([...tags].sort(), ['BUTTON', 'DIV', 'SECTION']);
}));

test('click passes node id and modifier state (shift/meta/ctrl) to onSelect', () => withDom(() => {
  const calls = [];
  const tree = createTree(new StubElement('div'), (id, multi) => calls.push([id, multi]));
  tree.render(normalizeSnapshot(createDemoSnapshot()));
  const row = rows(tree.element).find(r => r.dataset.nodeId === 'alpha.rcv');

  row.dispatch('click', {});
  row.dispatch('click', { shiftKey: true });
  row.dispatch('click', { metaKey: true });
  row.dispatch('click', { ctrlKey: true });
  row.dispatch('click', { altKey: true });
  // The flag is truthy/falsy (a bare click without modifiers yields undefined/false).
  assert.deepEqual(calls.map(([id]) => id), Array(5).fill('alpha.rcv'));
  assert.deepEqual(calls.map(([, multi]) => Boolean(multi)), [false, true, true, true, false]);
}));

test('re-render replaces rows and destroy() removes the pane from its host', () => withDom(() => {
  const host = new StubElement('div');
  const tree = createTree(host, () => {});
  const model = normalizeSnapshot(createDemoSnapshot());
  tree.render(model);
  const first = rows(tree.element).length;
  tree.render(model);
  assert.equal(rows(tree.element).length, first);

  tree.destroy();
  assert.equal(host.children.length, 0);
  assert.equal(tree.element.parent, null);
}));

test('createDemoSnapshot normalizes cleanly with every edge endpoint resolvable', () => {
  const snap = createDemoSnapshot();
  const model = normalizeSnapshot(snap);
  assert.equal(model.scope, 'demo/acme/session-1');
  assert.equal(model.rootId, 'acme');
  assert.equal(model.brand, 'Acme');
  assert.equal(model.live, true);
  assert.deepEqual(model.externals, ['ext.cli', 'ext.patch']);
  assert.deepEqual(model.substrates, ['sub.pool', 'sub.llm']);
  assert.equal(model.edges.length, snap.edges.length);
  assert.ok(model.edges.length > 0);
  for (const e of model.edges) {
    assert.ok(model.nodes.has(e.source), `edge ${e.id} source ${e.source}`);
    assert.ok(model.nodes.has(e.target), `edge ${e.id} target ${e.target}`);
  }
  assert.equal(new Set(model.edges.map(e => e.id)).size, model.edges.length);
  assert.equal(createDemoSnapshot('custom/scope').scope, 'custom/scope');
  assert.equal(normalizeSnapshot(createDemoSnapshot('custom/scope')).scope, 'custom/scope');
});

test('demoCogletViews producers return data-only descriptors', () => {
  const model = normalizeSnapshot(createDemoSnapshot());
  const isPlain = v => {
    if (v === null || ['string', 'number', 'boolean'].includes(typeof v)) return true;
    if (Array.isArray(v)) return v.every(isPlain);
    if (typeof v === 'object') {
      const proto = Object.getPrototypeOf(v);
      return (proto === Object.prototype || proto === null) && Object.values(v).every(isPlain);
    }
    return false; // functions, symbols, undefined, DOM nodes...
  };

  assert.deepEqual(Object.keys(demoCogletViews).sort(), ['llm-worker', 'merge-queue']);
  for (const [type, view] of Object.entries(demoCogletViews)) {
    const node = [...model.nodes.values()].find(n => n.cogletType === type);
    assert.ok(node, `fixture has a ${type} node`);
    const badges = view.cardBadges(node);
    const sections = view.inspectorSections(node);
    assert.ok(Array.isArray(badges) && badges.length > 0);
    assert.ok(Array.isArray(sections) && sections.length > 0);
    assert.ok(isPlain(badges), `${type} badges are plain data`);
    assert.ok(isPlain(sections), `${type} sections are plain data`);
    for (const d of [...badges, ...sections]) assert.equal(typeof d.type, 'string');
  }

  const mq = model.nodes.get('alpha.mgr');
  assert.deepEqual(demoCogletViews['merge-queue'].cardBadges(mq), [{ type: 'pills', items: ['merge-queue', 'healthy'] }]);
  const kv = demoCogletViews['merge-queue'].inspectorSections(mq)[0];
  assert.deepEqual(kv.items[0], ['Address', 'Acme.Alpha.Control.Manager']);

  const worker = model.nodes.get('alpha.run');
  assert.deepEqual(demoCogletViews['llm-worker'].cardBadges(worker), [{ type: 'pills', items: ['llm-worker', '1 sessions'] }]);
  const table = demoCogletViews['llm-worker'].inspectorSections(worker).find(s => s.type === 'table');
  assert.deepEqual(table.rows, [['alpha-session-1', 'fixture-model', 'running']]);
});

test('with subtitles a row says its status once', () => withDom(() => {
  const tree = createTree(new StubElement('div'), () => {}, { subtitles: true });
  tree.render(normalizeSnapshot({ scope: 's', edges: [], root: { id: 'r', label: 'Root', status: 'healthy', subtitle: '2 coglets', children: [
    { id: 'a', label: 'A', status: 'running', subtitle: 'running · 0 waiting' }, { id: 'b', label: 'B', status: 'idle' }] } }));
  assert.deepEqual(rows(tree.element).map(r => r.textContent),
    ['Root · healthy · 2 coglets', 'A · running · 0 waiting', 'B · idle']);
}));
