// Run from the repo root: node --test tools/console/tests/*.test.mjs
//
// Pins the viewport / regions / inspector / node-drag behavior of app.js that the other
// node tests do not reach (they cover reload/import/export/presence/search/live):
//   fit() + scaleAt() zoom/pan math and clamps, #plus/#minus/#fit, wheel zoom anchoring,
//   background pan, openRegion() dedupe / 100-view cap / parent chaining, region close
//   re-parenting, inspect() sections, and the node pointer drag (threshold, clamp, cancel).
// These were previously covered only by Playwright (component_drag.py, browser_smoke.py),
// which is not in required CI. Test-only: app.js / model.js are imported unmodified.
//
// Harness is a copy of static_controls.test.mjs (stub DOM + deferred fetch) extended with:
// settable viewport size, a captured viewport 'wheel' listener, pointer-capture recorders,
// and svg.getScreenCTM().inverse() = identity plus a DOMPoint stub, so client coordinates
// equal design-space coordinates inside the node drag handler.
//
// Observability limits (documented, not worked around in app.js):
//  * The stub's querySelectorAll() returns [], so syncPositions() (DOM transform rewrite
//    after a drag) and the inspect() `selected` class sweep over [data-node] are not
//    observable through the DOM. Node position is asserted through the canonical model:
//    the inspector's "File fields" JSON and the exported snapshot (structuredClone(data)).
//    The `selected` class is asserted by registering stub nodes with the document-level
//    querySelectorAll('[data-node]') in this file's install().
//  * Real CSS layout is absent: clientWidth/clientHeight are plain numbers.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

const demoText = readFileSync(fileURLToPath(new URL('../fixtures/demo.json', import.meta.url)), 'utf8');
const demo = JSON.parse(demoText);
const W = 700, H = 490;

// ---- minimal DOM stub -------------------------------------------------------
function stubElement(tag = 'div') {
  const attrs = new Map(), classes = new Set(), listeners = {};
  const el = {
    tag, hidden: false, textContent: '', value: '', disabled: false, open: false, dataset: {}, style: {}, children: [],
    clientWidth: 1000, clientHeight: 800, listeners, files: undefined, removed: false, captured: new Set(),
    classList: {
      toggle: (c, on) => { ((on ?? !classes.has(c)) ? classes.add(c) : classes.delete(c)); },
      add: c => classes.add(c), remove: c => classes.delete(c), contains: c => classes.has(c),
    },
    setAttribute(k, v) { attrs.set(k, String(v)); if (k.startsWith('data-')) el.dataset[k.slice(5)] = String(v); },
    getAttribute: k => attrs.get(k) ?? null,
    replaceChildren(...n) { el.children = [...n]; },
    append(...n) { el.children.push(...n); },
    prepend(...n) { el.children.unshift(...n); },
    remove() { el.removed = true; }, click() { el.onclick?.(); }, focus() {},
    showModal() { el.open = true; }, close() { el.open = false; },
    addEventListener(type, fn) { (listeners[type] ??= []).push(fn); },
    querySelector: sel => el.children.find(c => c.tag === sel) ?? stubElement(),
    querySelectorAll: () => [], closest: () => stubElement(),
    getBoundingClientRect: () => ({left: 0, top: 0}), matches: () => false,
    setPointerCapture(id) { el.captured.add(id); },
    hasPointerCapture: id => el.captured.has(id),
    releasePointerCapture(id) { el.captured.delete(id); },
  };
  return el;
}

function install() {
  const els = new Map(), timers = [], fetches = [];
  const byId = id => { if (!els.has(id)) els.set(id, stubElement()); return els.get(id); };
  const defineGlobal = (k, v) => Object.defineProperty(globalThis, k, {value: v, configurable: true, writable: true});
  const keydown = [];
  // Every stub element created through createElementNS with a data-node attribute is
  // tracked so document.querySelectorAll('[data-node]') can reach it (selected class).
  const nodeEls = [];
  defineGlobal('document', {
    querySelector: sel => {
      if (sel === 'dialog[open]') return byId('search-dialog').open ? byId('search-dialog') : null;
      if (sel === '#results button') return byId('results').children.find(c => c.tag === 'button') ?? null;
      return sel.startsWith('#') ? byId(sel.slice(1)) : stubElement();
    },
    querySelectorAll: sel => {
      if (sel === 'dialog[open]') return [byId('search-dialog')].filter(d => d.open);
      if (sel === '[data-node]') return nodeEls;
      return [];
    },
    createElement: tag => stubElement(tag),
    createElementNS: (_ns, tag) => {
      const e = stubElement(tag);
      const set = e.setAttribute;
      e.setAttribute = (k, v) => { set(k, v); if (k === 'data-node') nodeEls.push(e); };
      return e;
    },
  });
  defineGlobal('window', {addEventListener: (type, fn) => { if (type === 'keydown') keydown.push(fn); }});
  defineGlobal('location', {hash: '', pathname: '/'});
  defineGlobal('history', {replaceState() {}});
  defineGlobal('performance', {now: () => 0});
  defineGlobal('DOMPoint', class { constructor(x, y) { this.x = x; this.y = y; } matrixTransform() { return {x: this.x, y: this.y}; } });
  defineGlobal('setTimeout', (fn, ms) => { timers.push({fn, ms}); return timers.length; });
  defineGlobal('fetch', (url, init) => new Promise(resolve => fetches.push({url, init, resolve})));
  const pending = url => fetches.filter(f => f.url === url && !f.done);
  return {
    byId, timers, fetches, pending, keydown, nodeEls,
    respond(url, body) {
      const f = pending(url)[0]; assert.ok(f, `no pending fetch for ${url}`);
      f.done = true;
      const raw = typeof body === 'string' ? body : JSON.stringify(body);
      f.resolve({ok: true, text: async () => raw, json: async () => JSON.parse(raw)});
    },
    async tick(n = 8) { for (let i = 0; i < n; i++) await new Promise(r => setImmediate(r)); },
    text: id => byId(id).textContent,
    isError: () => byId('status').classList.contains('error'),
  };
}

let caseNo = 0;
async function boot(size) {
  const h = install();
  if (size) { h.byId('viewport').clientWidth = size[0]; h.byId('viewport').clientHeight = size[1]; }
  await import(`../app.js?case=${++caseNo}`);
  await h.tick();
  assert.equal(h.pending('/topology').length, 1);
  return h;
}
async function bootWith(text, size) {
  const h = await boot(size);
  h.respond('/topology', text);
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
  return h;
}
const bootDemo = size => bootWith(demoText, size);

// ---- helpers ------------------------------------------------------------------
// Parses plane.style.transform and returns {px, py, z}.
function view(h) {
  const t = h.byId('plane').style.transform;
  const m = /^translate\((-?[\d.e+-]+)px,(-?[\d.e+-]+)px\) scale\((-?[\d.e+-]+)\)$/.exec(t);
  assert.ok(m, `transform string shape: ${t}`);
  return {px: Number(m[1]), py: Number(m[2]), z: Number(m[3])};
}
const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg ?? ''} ${a} !~ ${b}`);
const regionEls = h => h.byId('plane').children;
// Region rectangles as exported by the app (ids/nodes/x/y/parent), read through #export.
function exportedRegions(h) {
  const blobs = [];
  const prev = globalThis.Blob;
  globalThis.Blob = class { constructor(p) { this.text = p.join(''); blobs.push(this); } };
  globalThis.URL.createObjectURL = () => 'blob:x';
  globalThis.URL.revokeObjectURL = () => {};
  h.byId('export').onclick();
  globalThis.Blob = prev;
  assert.equal(blobs.length, 1, 'export produced a snapshot');
  return JSON.parse(blobs[0].text);
}
// The expected fit() result for a set of {x,y} region origins.
function expectedFit(rs, vw, vh) {
  const left = Math.min(...rs.map(r => r.x)), top = Math.min(...rs.map(r => r.y));
  const right = Math.max(...rs.map(r => r.x + W)), bottom = Math.max(...rs.map(r => r.y + H));
  const z = Math.max(.08, Math.min(1, (vw - 45) / (right - left), (vh - 45) / (bottom - top)));
  return {z, px: (vw - (right - left) * z) / 2 - left * z, py: (vh - (bottom - top) * z) / 2 - top * z, left, top, right, bottom};
}
// Opens a node view through the search dialog (calls openRegion + inspect).
function openViaSearch(h, id) {
  h.byId('search-button').onclick();
  h.byId('query').value = id;
  h.byId('query').oninput();
  const button = h.byId('results').children.find(c => c.tag === 'button' && c.textContent.endsWith(' \u00b7 ' + id));
  assert.ok(button, `search result for ${id}`);
  button.onclick();
}
// Finds the rendered node <g> for `id` in a given region element's interior svg.
function nodeG(regionEl, id) {
  const svg = regionEl.children.find(c => c.tag === 'svg');
  const g = svg.children.find(c => c.dataset?.node === id);
  assert.ok(g, `node ${id} rendered in region`);
  // nodeView() reads g.ownerSVGElement for getScreenCTM() and g.closest('.region') on dblclick.
  g.ownerSVGElement = {getScreenCTM: () => ({inverse: () => ({})})};
  return g;
}
const evt = (over = {}) => ({button: 0, pointerId: 1, clientX: 0, clientY: 0, stopPropagation() {}, preventDefault() {}, ...over});

// ---- (1) fit ---------------------------------------------------------------------
test('fit(): demo topology zoom/pan follow the formula, text and transform string agree', async () => {
  const h = await bootDemo([1000, 800]);
  const rs = demo.layout.regions;
  const want = expectedFit(rs, 1000, 800);
  const v = view(h);
  assert.ok(v.z <= 1);
  near(v.z, want.z, 'zoom');
  near(v.px, want.px, 'pan x');
  near(v.py, want.py, 'pan y');
  assert.equal(h.text('zoom'), Math.round(v.z * 100) + '%');
  // Bounding box (in screen space) is centered in the viewport.
  near(want.left * v.z + v.px + ((want.right - want.left) * v.z) / 2, 500, 'center x');
  near(want.top * v.z + v.py + ((want.bottom - want.top) * v.z) / 2, 400, 'center y');
});

test('fit(): a large viewport caps zoom at 1; a tiny one floors it at 0.08', async () => {
  const big = await bootDemo([100000, 100000]);
  assert.equal(view(big).z, 1);
  assert.equal(big.text('zoom'), '100%');
  const tiny = await bootDemo([50, 50]);
  assert.equal(view(tiny).z, .08);
  assert.equal(tiny.text('zoom'), '8%');
});

test('fit(): #fit and the "f" shortcut refit after a zoom; resize also refits', async () => {
  const h = await bootDemo([1000, 800]);
  const fitted = view(h);
  h.byId('plus').onclick();
  assert.notEqual(view(h).z, fitted.z);
  h.byId('fit').onclick();
  assert.deepEqual(view(h), fitted);
  h.byId('minus').onclick();
  h.keydown[0]({key: 'f', target: {matches: () => false}, preventDefault() {}});
  assert.deepEqual(view(h), fitted);
});

test('fit(): with no regions it is a no-op (transform untouched)', async () => {
  const h = await boot([1000, 800]);
  // Nothing installed yet: never transformed.
  assert.equal(h.byId('plane').style.transform, undefined);
  h.byId('fit').onclick();
  assert.equal(h.byId('plane').style.transform, undefined);
  assert.equal(h.text('zoom'), '');
});

// ---- (2) #plus / #minus ----------------------------------------------------------
test('#plus/#minus scale by 1.2 and 1/1.2 about the viewport center (center is invariant)', async () => {
  const h = await bootDemo([1000, 800]);
  const a = view(h);
  const worldAtCenter = v => ({x: (500 - v.px) / v.z, y: (400 - v.py) / v.z});
  const w0 = worldAtCenter(a);
  h.byId('plus').onclick();
  const b = view(h);
  near(b.z, a.z * 1.2, 'plus zoom');
  near(worldAtCenter(b).x, w0.x, 'center x invariant'); near(worldAtCenter(b).y, w0.y, 'center y invariant');
  h.byId('minus').onclick();
  const c = view(h);
  near(c.z, a.z, 'minus undoes plus');
  near(c.px, a.px); near(c.py, a.py);
  assert.equal(h.text('zoom'), Math.round(c.z * 100) + '%');
});

test('#plus clamps at 2.5 and #minus at 0.08 after many clicks', async () => {
  const h = await bootDemo([1000, 800]);
  for (let i = 0; i < 40; i++) h.byId('plus').onclick();
  assert.equal(view(h).z, 2.5);
  assert.equal(h.text('zoom'), '250%');
  for (let i = 0; i < 80; i++) h.byId('minus').onclick();
  assert.equal(view(h).z, .08);
  assert.equal(h.text('zoom'), '8%');
});

// ---- (3) wheel ----------------------------------------------------------------------
test('wheel: deltaY -100 zooms in anchored at the cursor, positive deltaY zooms out, preventDefault called', async () => {
  const h = await bootDemo([1000, 800]);
  const viewport = h.byId('viewport');
  viewport.getBoundingClientRect = () => ({left: 20, top: 10});
  const [onWheel] = viewport.listeners.wheel;
  assert.ok(onWheel, 'wheel listener registered (passive:false is an addEventListener option)');
  const a = view(h);
  const cursor = {x: 300 - 20, y: 200 - 10}; // clientX/Y minus bounds
  const world = v => ({x: (cursor.x - v.px) / v.z, y: (cursor.y - v.py) / v.z});
  const w0 = world(a);
  let prevented = 0;
  onWheel({deltaY: -100, clientX: 300, clientY: 200, preventDefault() { prevented++; }});
  const b = view(h);
  assert.equal(prevented, 1);
  near(b.z, a.z * Math.exp(.1), 'zoom in factor');
  near(world(b).x, w0.x, 'world x under cursor'); near(world(b).y, w0.y, 'world y under cursor');
  onWheel({deltaY: 100, clientX: 300, clientY: 200, preventDefault() { prevented++; }});
  const c = view(h);
  assert.equal(prevented, 2);
  near(c.z, a.z, 'zoom out undoes zoom in');
  near(c.px, a.px); near(c.py, a.py);
  onWheel({deltaY: 500, clientX: 0, clientY: 0, preventDefault() {}});
  assert.ok(view(h).z < c.z, 'positive deltaY zooms out');
});

// ---- (4) background pan -----------------------------------------------------------------
test('pan: pointerdown on viewport or plane moves pan by the pointer delta and stops after pointerup', async () => {
  const h = await bootDemo([1000, 800]);
  const viewport = h.byId('viewport'), plane = h.byId('plane');
  for (const target of [viewport, plane]) {
    const a = view(h);
    viewport.onpointerdown({target, clientX: 100, clientY: 100, pointerId: 7});
    assert.ok(viewport.hasPointerCapture(7), 'pointer captured');
    viewport.onpointermove({clientX: 130, clientY: 80});
    let b = view(h);
    near(b.px, a.px + 30); near(b.py, a.py - 20); assert.equal(b.z, a.z);
    viewport.onpointermove({clientX: 90, clientY: 140}); // absolute vs. start, not cumulative
    b = view(h);
    near(b.px, a.px - 10); near(b.py, a.py + 40);
    viewport.onpointerup({});
    assert.equal(viewport.onpointermove, null, 'move handler removed on pointerup');
    const after = view(h);
    assert.deepEqual(after, b);
  }
});

test('pan: pointercancel also stops the pan; a non-background target does not start one', async () => {
  const h = await bootDemo([1000, 800]);
  const viewport = h.byId('viewport');
  viewport.onpointerdown({target: viewport, clientX: 0, clientY: 0, pointerId: 1});
  assert.equal(typeof viewport.onpointermove, 'function');
  viewport.onpointercancel({});
  assert.equal(viewport.onpointermove, null);
  const a = view(h);
  viewport.onpointermove = null;
  viewport.onpointerdown({target: stubElement('section'), clientX: 0, clientY: 0, pointerId: 2});
  assert.equal(viewport.onpointermove, null, 'no move handler installed');
  assert.equal(viewport.hasPointerCapture(2), false, 'no capture taken');
  assert.deepEqual(view(h), a);
});

// ---- (5) openRegion -------------------------------------------------------------------------
test('openRegion: opening the same node twice yields one region and raises its zIndex', async () => {
  const h = await bootDemo([1000, 800]);
  const before = regionEls(h).length;
  openViaSearch(h, 'dog.motion');
  assert.equal(regionEls(h).length, before + 1);
  const el = regionEls(h).at(-1);
  const z1 = el.style.zIndex;
  const other = regionEls(h)[0];
  assert.ok(z1 > other.style.zIndex, 'newest is on top');
  // Raise the first region by re-opening its node, then re-open the new one again.
  openViaSearch(h, 'world');
  assert.equal(regionEls(h).length, before + 1, 'no duplicate for an existing node');
  assert.ok(other.style.zIndex > z1, 'existing region bumped above the newest');
  openViaSearch(h, 'dog.motion');
  assert.equal(regionEls(h).length, before + 1);
  assert.ok(el.style.zIndex > other.style.zIndex);
  assert.equal(h.isError(), false);
});

test('openRegion: no-op when nothing is loaded', async () => {
  const h = await boot([1000, 800]);
  h.byId('root').onclick();
  assert.equal(regionEls(h).length, 0);
  assert.equal(h.byId('plane').style.transform, undefined);
});

test('openRegion: first root is at 35,45; later roots go right of the max x+W; child opens at parent.x+W+65 / parent.y+90', async () => {
  const d = structuredClone(demo);
  d.layout.regions = [];
  const h = await bootWith(JSON.stringify(d), [1000, 800]);
  assert.equal(regionEls(h).length, 0);
  h.byId('root').onclick(); // world
  let rs = exportedRegions(h).layout.regions;
  assert.deepEqual(rs.map(({id, ...r}) => r), [{node: 'world', x: 35, y: 45}]);
  assert.match(rs[0].id, /^view-new-\d+$/);
  // Second root (no parent) is placed right of the existing view.
  openViaSearch(h, 'cogent');
  rs = exportedRegions(h).layout.regions;
  assert.deepEqual(rs[1], {id: rs[1].id, node: 'cogent', x: 35 + W + 65, y: 45});
  assert.equal('parent' in rs[1], false);
});

test('openRegion: double-clicking a node inside a region opens a child with parent set at parent.x+700+65', async () => {
  const h = await bootDemo([1000, 800]);
  // Open a fresh view for dog.motion's runtime from within the world region's interior.
  const worldEl = regionEls(h)[0], worldRegion = demo.layout.regions[0];
  const dog = nodeG(worldEl, 'dog');
  dog.closest = () => ({dataset: {region: worldRegion.id}});
  const dblclick = dog.listeners.dblclick[0];
  dblclick({stopPropagation() {}});
  const rs = exportedRegions(h).layout.regions;
  const child = rs.find(r => r.node === 'dog');
  assert.ok(child, 'dog view opened');
  assert.equal(child.parent, worldRegion.id);
  assert.equal(child.x, worldRegion.x + 700 + 65);
  assert.equal(child.y, worldRegion.y + 90);
});

test('openRegion: coordinates of a child opened from a far-right parent are capped at 99000', async () => {
  const d = structuredClone(demo);
  d.layout.regions = [{id: 'far', node: 'world', x: 99900, y: 99900}];
  const h = await bootWith(JSON.stringify(d), [1000, 800]);
  const g = nodeG(regionEls(h)[0], 'dog');
  g.closest = () => ({dataset: {region: 'far'}});
  g.listeners.dblclick[0]({stopPropagation() {}});
  const child = exportedRegions(h).layout.regions.find(r => r.node === 'dog');
  assert.equal(child.x, 99000);
  assert.equal(child.y, 99000);
  assert.equal(child.parent, 'far');
});

// world -> a0 -> 110 assembly leaves: 112 nodes, well within the 500-node cap, so the real
// 100-view cap can be exercised with a synthetic (parseTopology-valid) document.
function bigTopology(n = 110) {
  const kids = Array.from({length: n}, (_, i) => `leaf${i}`);
  const node = (id, kind, children = []) => ({id, kind, label: id, children, position: {x: 40, y: 60}});
  return {
    schemaVersion: 1, root: 'world',
    nodes: [node('world', 'world', ['a0']), node('a0', 'assembly', kids), ...kids.map(id => node(id, 'assembly'))],
    edges: [], presence: {known: false, present: [], attention: null, limit: 0}, layout: {regions: []},
  };
}

test('openRegion: 100 distinct views are allowed, the 101st reports an error and adds no region', async () => {
  const h = await bootWith(JSON.stringify(bigTopology()), [1000, 800]);
  h.byId('root').onclick(); // 1
  openViaSearch(h, 'a0'); // 2
  for (let i = 0; i < 98; i++) openViaSearch(h, `leaf${i}`);
  assert.equal(regionEls(h).length, 100);
  assert.equal(h.isError(), false);
  openViaSearch(h, 'leaf98');
  assert.equal(regionEls(h).length, 100, 'no 101st region');
  assert.equal(h.text('status'), 'At most 100 open views. Close a view first.');
  assert.equal(h.isError(), true);
  // Re-opening an existing view at the cap still works (dedupe precedes the cap check).
  openViaSearch(h, 'leaf0');
  assert.equal(regionEls(h).length, 100);
  // Closing one view frees a slot.
  regionEls(h).at(-1).children[0].children.find(c => c.tag === 'button').onclick();
  assert.equal(regionEls(h).filter(r => !r.removed).length, 99);
  openViaSearch(h, 'leaf98');
  assert.equal(exportedRegions(h).layout.regions.length, 100);
});

test('region close: removes the region, drops `parent` from its children, redraws links, reports status', async () => {
  const h = await bootDemo([1000, 800]);
  const links = h.byId('links');
  assert.equal(links.children.length, 3, 'one link path per parented region');
  const [world, , cogent] = regionEls(h);
  const closeOf = r => r.children[0].children.find(c => c.tag === 'button');
  closeOf(cogent).onclick();
  assert.equal(cogent.removed, true);
  assert.equal(h.text('status'), 'View closed. Runtime and synthetic observations unchanged.');
  let rs = exportedRegions(h).layout.regions;
  assert.deepEqual(rs.map(r => r.id), ['view-world', 'view-mac', 'view-factory']);
  assert.equal(rs.find(r => r.id === 'view-factory').parent, undefined, 'child of closed region is orphaned');
  assert.equal(rs.find(r => r.id === 'view-mac').parent, 'view-world', 'unrelated child keeps its parent');
  assert.equal(links.children.length, 1, 'only the mac link remains');
  // Closing the parent of the last link empties the link layer.
  closeOf(world).onclick();
  assert.equal(links.children.length, 0);
  assert.equal(exportedRegions(h).layout.regions.find(r => r.id === 'view-mac').parent, undefined);
});

test('links(): each link path starts at the parent right-middle and ends at the child left-middle', async () => {
  const h = await bootDemo([1000, 800]);
  const paths = h.byId('links').children.map(p => p.getAttribute('d'));
  const r = Object.fromEntries(demo.layout.regions.map(x => [x.id, x]));
  const exp = c => { const p = r[c.parent], x = p.x + W, y = p.y + H / 2, a = c.x, b = c.y + H / 2;
    return `M${x + 100000} ${y + 100000} C${x + 100100} ${y + 100000},${a + 99900} ${b + 100000},${a + 100000} ${b + 100000}`; };
  assert.deepEqual(paths, demo.layout.regions.filter(c => c.parent).map(exp));
});

// ---- (6) inspect ---------------------------------------------------------------------------------
const details = h => h.byId('details').children;
const sections = h => {
  const out = {};
  for (let i = 0; i < details(h).length; i += 2) out[details(h)[i].textContent] = details(h)[i + 1].textContent;
  return out;
};
test('inspect(): Identity JSON, sections order, physicalRuntime and presence', async () => {
  const h = await bootDemo([1000, 800]);
  openViaSearch(h, 'hub.router');
  assert.equal(h.byId('inspector').hidden, false);
  assert.equal(h.text('detail-title'), 'Router / attention');
  assert.deepEqual(details(h).filter(c => c.tag === 'h3').map(c => c.textContent), ['Identity', 'State', 'Metrics', 'Logs', 'File fields']);
  const node = demo.nodes.find(n => n.id === 'hub.router');
  const identity = JSON.parse(sections(h).Identity);
  assert.deepEqual(identity, {
    id: 'hub.router', kind: 'coglet', physicalRuntime: 'hub.runtime',
    status: node.status ?? 'unknown', connection: node.connection ?? 'unknown', presence: 'attention',
  });
  assert.deepEqual(JSON.parse(sections(h)['File fields']), node);
  // Strings are shown raw; other values are JSON.stringify'd; missing ones read "unknown".
  const sec = sections(h);
  for (const [label, key] of [['State', 'state'], ['Metrics', 'metrics'], ['Logs', 'logs']]) {
    const v = node[key];
    assert.equal(sec[label], v === undefined ? 'unknown' : typeof v === 'string' ? v : JSON.stringify(v, null, 2), label);
  }
});

test('inspect(): a node outside any runtime reports physicalRuntime "unknown"; assemblies are not owners', async () => {
  const h = await bootDemo([1000, 800]);
  openViaSearch(h, 'cogent');
  const identity = JSON.parse(sections(h).Identity);
  assert.equal(identity.physicalRuntime, 'unknown');
  assert.equal(identity.kind, 'assembly');
  assert.equal(identity.presence, 'aggregate');
  openViaSearch(h, 'world');
  assert.equal(JSON.parse(sections(h).Identity).physicalRuntime, 'unknown');
});

test('inspect(): non-string State/Metrics/Logs values are JSON.stringify\'d (2-space)', async () => {
  const d = structuredClone(demo);
  const n = d.nodes.find(x => x.id === 'dog.motion');
  n.state = {mode: 'walk', n: 1}; n.metrics = [1, 2]; n.logs = 'plain text';
  const h = await bootWith(JSON.stringify(d), [1000, 800]);
  openViaSearch(h, 'dog.motion');
  const sec = sections(h);
  assert.equal(sec.State, JSON.stringify({mode: 'walk', n: 1}, null, 2));
  assert.equal(sec.Metrics, JSON.stringify([1, 2], null, 2));
  assert.equal(sec.Logs, 'plain text');
  assert.equal(JSON.parse(sec.Identity).physicalRuntime, 'dog.runtime');
});

test('inspect(): selecting another node moves the "selected" class; #close-inspector and Escape hide the panel', async () => {
  const h = await bootDemo([1000, 800]);
  const mk = id => { const g = stubElement('g'); g.dataset.node = id; h.nodeEls.push(g); return g; };
  const a = mk('dog.motion'), b = mk('dog.perception');
  openViaSearch(h, 'dog.motion');
  assert.equal(a.classList.contains('selected'), true);
  assert.equal(b.classList.contains('selected'), false);
  openViaSearch(h, 'dog.perception');
  assert.equal(a.classList.contains('selected'), false, 'previous selection loses the class');
  assert.equal(b.classList.contains('selected'), true);
  h.byId('close-inspector').onclick();
  assert.equal(h.byId('inspector').hidden, true);
  openViaSearch(h, 'dog.motion');
  assert.equal(h.byId('inspector').hidden, false);
  h.keydown[0]({key: 'Escape', target: {matches: () => false}, preventDefault() {}});
  assert.equal(h.byId('inspector').hidden, true);
});

test('inspect(): clicking a node inspects it; opening a view hides a previously open inspector first', async () => {
  const h = await bootDemo([1000, 800]);
  const g = nodeG(regionEls(h)[0], 'mac');
  g.listeners.click[0]({stopPropagation() {}});
  assert.equal(h.byId('inspector').hidden, false);
  assert.equal(h.text('detail-title'), demo.nodes.find(n => n.id === 'mac').label);
  h.byId('root').onclick(); // openRegion hides the inspector even when the view already exists
  assert.equal(h.byId('inspector').hidden, true);
});

// ---- (7) node drag ----------------------------------------------------------------------------------------
async function dragFixture() {
  const h = await bootDemo([1000, 800]);
  const g = nodeG(regionEls(h)[0], 'dog'); // dog starts at x:80,y:235
  const down = (x, y, over) => g.listeners.pointerdown[0](evt({clientX: x, clientY: y, ...over}));
  const move = (x, y, over) => g.onpointermove(evt({clientX: x, clientY: y, ...over}));
  const click = () => g.listeners.click[0]({stopPropagation() {}});
  const pos = () => exportedRegions(h).nodes.find(n => n.id === 'dog').position;
  return {h, g, down, move, click, pos};
}

test('drag: a 3px move does not drag and the following click inspects', async () => {
  const {h, g, down, move, click, pos} = await dragFixture();
  down(100, 100);
  assert.ok(g.hasPointerCapture(1));
  move(103, 100);
  assert.deepEqual(pos(), {x: 80, y: 235});
  g.onpointerup(evt({clientX: 103, clientY: 100}));
  assert.equal(h.text('status').startsWith('Component moved'), false, 'no move status for a click');
  assert.equal(g.hasPointerCapture(1), false, 'capture released');
  click();
  assert.equal(h.byId('inspector').hidden, false);
  assert.equal(h.text('detail-title'), demo.nodes.find(n => n.id === 'dog').label);
});

test('drag: a 40px move shifts n.position by the pointer delta; pointerup emits the moved status and the next click is suppressed exactly once', async () => {
  const {h, g, down, move, click, pos} = await dragFixture();
  down(100, 100);
  move(140, 120);
  assert.deepEqual(pos(), {x: 120, y: 255});
  move(150, 90); // delta is vs. the drag start, not cumulative
  assert.deepEqual(pos(), {x: 130, y: 225});
  g.onpointerup(evt({clientX: 150, clientY: 90}));
  assert.equal(h.text('status'), 'Component moved \u00b7 Export JSON saves positions. Source file unchanged.');
  assert.equal(g.onpointermove, null); assert.equal(g.onpointerup, null);
  assert.equal(g.onpointercancel, null); assert.equal(g.onlostpointercapture, null);
  assert.equal(g.hasPointerCapture(1), false);
  click();
  assert.equal(h.byId('inspector').hidden, true, 'click right after a real drag is suppressed');
  click();
  assert.equal(h.byId('inspector').hidden, false, 'second click inspects: suppression is one-shot');
});

test('drag: extreme moves clamp to x in [12,510] and y in [24,300]', async () => {
  const {g, down, move, pos} = await dragFixture();
  down(100, 100);
  move(5000, 5000);
  assert.deepEqual(pos(), {x: 510, y: 300});
  move(-5000, -5000);
  assert.deepEqual(pos(), {x: 12, y: 24});
  move(100 + 20, 100 + 10); // back inside the range, relative to the original position
  assert.deepEqual(pos(), {x: 100, y: 245});
  g.onpointerup(evt());
});

test('drag: pointercancel and Escape restore the original position and emit the cancelled status', async () => {
  for (const how of ['pointercancel', 'lostpointercapture', 'escape']) {
    const {h, g, down, move, pos} = await dragFixture();
    down(100, 100);
    move(160, 160);
    assert.deepEqual(pos(), {x: 140, y: 295}, how);
    if (how === 'pointercancel') g.onpointercancel(evt());
    else if (how === 'lostpointercapture') g.onlostpointercapture(evt());
    else h.keydown[0]({key: 'Escape', target: {matches: () => false}, preventDefault() {}});
    assert.equal(h.text('status'), 'Component move cancelled.', how);
    assert.deepEqual(pos(), {x: 80, y: 235}, `${how} restores`);
    assert.equal(g.hasPointerCapture(1), false, how);
    assert.equal(g.onpointermove, null, how);
  }
});

test('drag: a cancel without any real movement emits no status', async () => {
  const {h, g, down, move} = await dragFixture();
  const before = h.text('status');
  down(100, 100);
  move(101, 101);
  g.onpointercancel(evt());
  assert.equal(h.text('status'), before);
});

test('drag: events from another pointerId are ignored', async () => {
  const {g, down, move, pos} = await dragFixture();
  down(100, 100, {pointerId: 1});
  move(200, 200, {pointerId: 2});
  assert.deepEqual(pos(), {x: 80, y: 235});
  g.onpointerup(evt({pointerId: 2}));
  assert.equal(typeof g.onpointermove, 'function', 'foreign pointerup did not end the drag');
  g.onpointercancel(evt({pointerId: 2}));
  assert.equal(typeof g.onpointermove, 'function', 'foreign pointercancel did not end the drag');
  g.onpointerup(evt({pointerId: 1}));
  assert.equal(g.onpointermove, null);
});

test('drag: a second pointerdown while a drag is active is ignored; non-primary buttons never start one', async () => {
  const {g, down, move, pos} = await dragFixture();
  down(100, 100, {button: 2});
  assert.equal(g.hasPointerCapture(1), false, 'right button does not capture');
  assert.equal(g.onpointermove, undefined);
  down(100, 100, {pointerId: 1});
  const first = g.onpointermove;
  down(500, 500, {pointerId: 2}); // cancelComponentDrag is set -> ignored
  assert.equal(g.onpointermove, first, 'handlers not replaced');
  assert.equal(g.hasPointerCapture(2), false, 'second pointer not captured');
  move(140, 100, {pointerId: 1});
  assert.deepEqual(pos(), {x: 120, y: 235}, 'original drag continues with its own start');
  g.onpointerup(evt({pointerId: 1}));
  // After the drag ends a new pointerdown is accepted again.
  down(0, 0, {pointerId: 3});
  assert.equal(g.hasPointerCapture(3), true);
  g.onpointerup(evt({pointerId: 3}));
});

test('drag: the pointerdown bubbling is stopped so the viewport background pan does not start', async () => {
  const {g} = await dragFixture();
  let stopped = 0;
  g.listeners.pointerdown[0](evt({clientX: 1, clientY: 1, stopPropagation() { stopped++; }}));
  assert.equal(stopped, 1);
  g.onpointerup(evt());
});
