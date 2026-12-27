// Run from the repo root: node --test tools/console/tests/*.test.mjs
//
// Pins the stateful live-follow controller in app.js (followLive / readTail /
// clear / install / inspect) with a minimal DOM stub, a deferred fake fetch and a
// fake setTimeout queue. Test-only: app.js is imported unmodified. The module has
// top-level side effects (it calls followLive() when the URL hash carries a live
// token), so every case installs a fresh stub on globalThis and then imports a
// distinct `app.js?case=N` URL to get a fresh module instance.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {parseTopology} from '../model.js';

const demo = JSON.parse(readFileSync(fileURLToPath(new URL('../fixtures/demo.json', import.meta.url)), 'utf8'));
const hex = s => Buffer.from(s, 'utf8').toString('hex');
const HUB = 'abcdef0123456789abcdef';
const COGLET = 'hub.router';
const SESSION = 'session-1';

// ---- minimal DOM stub -------------------------------------------------------
// Focus: elements made by createElement are attached only while they have a parent
// chain up to a queried root; a detached or disabled element cannot hold focus.
let focused = null;
const body = {tag: 'body', dataset: {}, root: true};
const connected = e => !!e && (e.root || connected(e.parent));

function stubElement(tag = 'div') {
  const attrs = new Map(), classes = new Set(), listeners = {};
  const adopt = n => { for (const c of n) if (c && typeof c === 'object') c.parent = el; return n; };
  const el = {
    tag, parent: null, focusCalls: [], hidden: false, textContent: '', value: '', disabled: false, open: false, dataset: {}, style: {}, children: [],
    clientWidth: 1000, clientHeight: 800, listeners,
    classList: {
      toggle: (c, on) => { ((on ?? !classes.has(c)) ? classes.add(c) : classes.delete(c)); },
      add: c => classes.add(c), remove: c => classes.delete(c), contains: c => classes.has(c),
    },
    setAttribute(k, v) { attrs.set(k, String(v)); if (k === 'id') el.id = String(v); if (k.startsWith('data-')) el.dataset[k.slice(5)] = String(v); },
    getAttribute: k => attrs.get(k) ?? null,
    replaceChildren(...n) { for (const c of el.children) c.parent = null; el.children = adopt(n); },
    append(...n) { el.children.push(...adopt(n)); },
    prepend(...n) { el.children.unshift(...adopt(n)); },
    remove() { if (el.parent) el.parent.children = el.parent.children.filter(c => c !== el); el.parent = null; },
    focus(options) { if (el.disabled || !connected(el)) return; focused = el; el.focusCalls.push(options); },
    click() { el.onclick?.(); }, showModal() {}, close() {},
    addEventListener(type, fn) { (listeners[type] ??= []).push(fn); },
    // draw() looks up its interior svg through the region element it created.
    querySelector: sel => el.children.find(c => c.tag === sel) ?? stubElement(),
    querySelectorAll: sel => { const found = []; if (sel === '[data-node]') walk(el, e => { if (e !== el && e.dataset?.node) found.push(e); }); return found; },
    closest: sel => { for (let e = el; e; e = e.parent) if (sel === '.region' && e.getAttribute('class') === 'region') return e; return stubElement(); },
    getBoundingClientRect: () => ({left: 0, top: 0}), setPointerCapture() {}, matches: () => false,
  };
  return el;
}

function walk(el, fn) { fn(el); for (const c of el.children ?? []) if (c && typeof c === 'object') walk(c, fn); }

// Installs the globals app.js touches and returns handles to drive them. Globals are
// not restored: node --test runs each test file in its own process.
function install({hash = '#live=tok'} = {}) {
  const els = new Map(), timers = [], fetches = [];
  let now = 0;
  const byId = id => { if (!els.has(id)) els.set(id, Object.assign(stubElement(), {root: true})); return els.get(id); };
  focused = null;
  const defineGlobal = (k, v) => Object.defineProperty(globalThis, k, {value: v, configurable: true, writable: true});
  defineGlobal('document', {
    body,
    get activeElement() { return connected(focused) ? focused : body; },
    querySelector: sel => (sel.startsWith('#') ? byId(sel.slice(1)) : stubElement()),
    querySelectorAll: () => [],
    createElement: tag => stubElement(tag),
    createElementNS: (_ns, tag) => stubElement(tag),
  });
  defineGlobal('window', {addEventListener() {}});
  defineGlobal('location', {hash, pathname: '/'});
  defineGlobal('history', {replaceState() {}});
  defineGlobal('performance', {now: () => now});
  AbortSignal.timeout = () => undefined;
  // Fake timer queue: nothing runs until a test calls fire().
  defineGlobal('setTimeout', (fn, ms) => { timers.push({fn, ms}); return timers.length; });
  // Each fetch is deferred so a test can resolve it later (or after an epoch change).
  defineGlobal('fetch', (url, init) => new Promise(resolve => fetches.push({url, init, resolve})));
  const pending = url => fetches.filter(f => f.url === url && !f.done);
  return {
    byId, timers, fetches, pending,
    setNow: n => { now = n; },
    // Resolve the oldest unresolved fetch for `url` with a JSON body.
    respond(url, body, {ok = true} = {}) {
      const f = pending(url)[0]; assert.ok(f, `no pending fetch for ${url}`);
      f.done = true;
      f.resolve({ok, json: async () => body, text: async () => JSON.stringify(body)});
    },
    async tick(n = 8) { for (let i = 0; i < n; i++) await new Promise(r => setImmediate(r)); },
    // Run the next queued fake timer (the poll rescheduler).
    async fire() { const t = timers.shift(); assert.ok(t, 'no timer queued'); t.fn(); await this.tick(); return t; },
    // Find the rendered node group (created by nodeView) for an id.
    nodeGroup(id) {
      let found; walk(this.byId('plane'), e => { if (e.dataset?.node === id && e.listeners?.click) found = e; });
      return found;
    },
    // Find a rendered active-signal path for an edge id.
    hasSignal(edge) {
      let found = false; walk(this.byId('plane'), e => { if (e.dataset?.edge === edge) found = true; });
      return found;
    },
    text: id => byId(id).textContent,
  };
}

let caseNo = 0;
async function boot(opts) {
  const h = install(opts);
  await import(`../app.js?case=${++caseNo}`);
  await h.tick();
  return h;
}

const snapshot = (over = {}) => ({
  session: SESSION, hub: HUB, published_at: 7, presence_revision: null, tail_enabled: true,
  topology: structuredClone(demo), events: [], ...over,
});

// Open the root view, then click a rendered node to inspect it.
async function select(h, id = COGLET) {
  h.byId('root').onclick();
  await h.tick();
  const g = h.nodeGroup(id);
  assert.ok(g, `node ${id} rendered`);
  g.listeners.click[0]({stopPropagation() {}});
  await h.tick();
}
const tailButton = h => h.byId('details').children.find(c => c.tag === 'button');
const buttonLabel = h => tailButton(h)?.textContent;
const tailBody = (over = {}) => ({target: COGLET, session: SESSION, hex: hex('hello\n'), next_offset: '6', ...over});
const tailRequests = h => h.fetches.filter(f => f.url === '/tail').length;

// Boot, deliver the first snapshot and select the coglet.
async function live(snapshotOver, opts) {
  const h = await boot(opts);
  h.respond('/live', snapshot(snapshotOver));
  await h.tick();
  await select(h);
  return h;
}

// ---- (1) first poll installs topology + provenance --------------------------
test('first /live poll installs the topology and sets LIVE provenance (presence unknown)', async () => {
  const h = install();
  h.byId('live').hidden = true; // seed hidden so the assertion below is not vacuous
  await import(`../app.js?case=${++caseNo}`);
  await h.tick();
  assert.equal(h.byId('live').hidden, false);
  assert.equal(h.text('mode'), 'LIVE \u00b7 READ ONLY');
  assert.equal(h.pending('/live').length, 1);
  assert.equal(h.pending('/live')[0].init.headers.Authorization, 'Bearer tok');
  h.respond('/live', snapshot());
  await h.tick();
  assert.equal(h.text('source'), `LIVE \u00b7 router ${HUB.slice(0, 12)} \u00b7 published 7 \u00b7 presence unknown`);
  assert.equal(h.text('title'), demo.title);
  assert.match(h.text('status'), /^\d+ live objects \u00b7 0 retained event observations/);
  assert.equal(h.byId('status').classList.contains('error'), false);
  assert.equal(h.timers.at(-1).ms, 1000);
});

test('provenance carries a numeric presence revision when published', async () => {
  const h = await boot();
  h.respond('/live', snapshot({presence_revision: 42}));
  await h.tick();
  assert.ok(h.text('source').endsWith('published 7 \u00b7 presence 42'));
});

// ---- (2) failures clear the workspace and keep polling ----------------------
test('a non-ok /live response clears the workspace, marks error and still reschedules at 1000ms', async () => {
  const h = await live();
  assert.equal(h.byId('inspector').hidden, false);
  await h.fire(); // next poll
  h.respond('/live', {}, {ok: false});
  await h.tick();
  assert.equal(h.text('source'), 'LIVE UNAVAILABLE \u00b7 observations cleared');
  assert.equal(h.text('status'), 'Live export unavailable, invalid or stale');
  assert.equal(h.byId('status').classList.contains('error'), true);
  assert.equal(h.text('title'), 'No topology loaded');
  assert.equal(h.byId('inspector').hidden, true);
  assert.equal(h.text('detail-title'), '');
  assert.equal(h.byId('details').children.length, 0);
  assert.equal(h.timers.length, 1);
  assert.equal(h.timers[0].ms, 1000);
});

test('a parseTopology failure clears the workspace identically and recovers on the next poll', async () => {
  const h = await boot();
  const bad = snapshot(); bad.topology.schemaVersion = 2;
  h.respond('/live', bad);
  await h.tick();
  assert.equal(h.text('source'), 'LIVE UNAVAILABLE \u00b7 observations cleared');
  assert.equal(h.text('status'), 'schemaVersion must be 1');
  assert.equal(h.byId('status').classList.contains('error'), true);
  assert.equal(h.timers.at(-1).ms, 1000);
  await h.fire();
  h.respond('/live', snapshot());
  await h.tick();
  assert.match(h.text('source'), /^LIVE \u00b7 router /);
  assert.equal(h.byId('status').classList.contains('error'), false);
});

// ---- (3) session change resets seenEvents / activity ------------------------
test('a changed snapshot.session clears seenEvents/activity so a re-delivered event is active again', async () => {
  const h = await boot();
  const event = {source: 'hub.router', target: 'hub.memory', seq: 1, correlation_id: 'c'};
  h.setNow(1000);
  h.respond('/live', snapshot({events: [event]}));
  await h.tick();
  h.byId('root').onclick(); await h.tick();
  assert.equal(h.hasSignal('e5'), true, 'first delivery marks the edge active');
  // Same session, same event, after the 1800ms window: de-duplicated, so it stays idle.
  h.setNow(5000);
  await h.fire();
  h.respond('/live', snapshot({events: [event]}));
  await h.tick();
  assert.equal(h.hasSignal('e5'), false, 'duplicate in the same session does not re-activate the edge');
  // New session: bookkeeping reset, so the same event key is new again.
  h.setNow(6000);
  await h.fire();
  h.respond('/live', snapshot({session: 'session-2', events: [event]}));
  await h.tick();
  h.byId('root').onclick(); await h.tick();
  assert.equal(h.hasSignal('e5'), true, 'event re-delivered after a session change marks its edge active');
});

// ---- (4) tail_enabled gating ------------------------------------------------
test('tail_enabled !== true hides the read-tail button for coglet nodes', async () => {
  for (const tail_enabled of [false, undefined, 'true', 1]) {
    const h = await live({tail_enabled});
    assert.equal(h.byId('inspector').hidden, false);
    assert.equal(tailButton(h), undefined, `no button for tail_enabled=${String(tail_enabled)}`);
  }
});

test('tail_enabled === true shows Read log tail, then Read next log tail after a captured tail', async () => {
  const h = await live();
  assert.equal(buttonLabel(h), 'Read log tail');
  tailButton(h).onclick();
  await h.tick();
  const req = h.pending('/tail')[0];
  assert.deepEqual(JSON.parse(req.init.body), {target: COGLET, from_offset: '0'});
  assert.equal(req.init.headers.Authorization, 'Bearer tok');
  h.respond('/tail', tailBody());
  await h.tick();
  assert.equal(buttonLabel(h), 'Read next log tail');
  const pre = h.byId('details').children.filter(c => c.tag === 'pre').map(c => c.textContent);
  assert.ok(pre.includes('hello\n'), 'captured text shown in the Logs section');
  const headings = h.byId('details').children.filter(c => c.tag === 'h3').map(c => c.textContent);
  assert.ok(headings.includes('Captured log tail \u00b7 offset 6'));
  // The next request resumes from the captured offset.
  tailButton(h).onclick();
  await h.tick();
  assert.equal(JSON.parse(h.pending('/tail')[0].init.body).from_offset, '6');
});

test('non-coglet nodes never get the read-tail button', async () => {
  const h = await live();
  h.nodeGroup('hub').listeners.click[0]({stopPropagation() {}});
  await h.tick();
  assert.equal(h.text('detail-title'), 'Hub');
  assert.equal(tailButton(h), undefined);
});

// ---- (5) readTail fencing ---------------------------------------------------
for (const [name, over] of [['target', {target: 'hub.memory'}], ['session', {session: 'other'}]]) {
  test(`readTail rejects a response whose ${name} differs and deletes the liveLogs entry`, async () => {
    const h = await live();
    // Capture a good tail first so there is an entry to delete.
    tailButton(h).onclick(); await h.tick();
    h.respond('/tail', tailBody()); await h.tick();
    assert.equal(buttonLabel(h), 'Read next log tail');
    tailButton(h).onclick(); await h.tick();
    h.respond('/tail', tailBody(over)); await h.tick();
    assert.equal(h.text('status'), 'Log source changed; request again');
    assert.equal(h.byId('status').classList.contains('error'), true);
    assert.equal(buttonLabel(h), 'Read log tail', 'liveLogs entry deleted');
  });
}

test('a /tail response arriving after the epoch changed is dropped without touching state', async () => {
  for (const respond of [h => h.respond('/tail', tailBody()), h => h.respond('/tail', {}, {ok: false})]) {
    const h = await live();
    tailButton(h).onclick(); await h.tick();
    // followLive again (the #live button) bumps the epoch and clears the workspace.
    h.byId('live').onclick();
    await h.tick();
    const before = {status: h.text('status'), title: h.text('title'), inspector: h.byId('inspector').hidden};
    assert.equal(before.inspector, true);
    respond(h);
    await h.tick();
    assert.equal(h.text('status'), before.status);
    assert.equal(h.text('title'), before.title);
    assert.equal(h.byId('inspector').hidden, true, 'stale response does not re-inspect');
    assert.equal(h.byId('status').classList.contains('error'), false);
    assert.equal(h.text('detail-title'), '');
  }
});

// ---- (6) tailBusy re-entrancy ----------------------------------------------
test('tailBusy blocks a second concurrent readTail', async () => {
  const h = await live();
  const first = tailButton(h);
  first.onclick(); await h.tick();
  assert.equal(tailRequests(h), 1);
  // The in-flight inspect() re-rendered the button disabled; the old handler is a no-op too.
  assert.equal(tailButton(h).disabled, true);
  first.onclick(); tailButton(h).onclick(); await h.tick();
  assert.equal(tailRequests(h), 1, 'no second /tail request while busy');
  h.respond('/tail', tailBody()); await h.tick();
  assert.equal(tailButton(h).disabled, false);
  tailButton(h).onclick(); await h.tick();
  assert.equal(tailRequests(h), 2, 'allowed again once the first settled');
});

// The demo topology with other fields on the inspected coglet.
function relabelled(over = {label: 'Router, renamed'}) {
  const topology = structuredClone(demo);
  Object.assign(topology.nodes.find(n => n.id === COGLET), over);
  return topology;
}

// ---- (7) focus survives redraws ---------------------------------------------
async function nextPoll(h, over) {
  await h.fire();
  h.respond('/live', snapshot(over));
  await h.tick();
}
// The demo topology without one node.
function without(id) {
  const topology = structuredClone(demo);
  topology.nodes = topology.nodes.filter(n => n.id !== id);
  for (const n of topology.nodes) n.children = n.children.filter(c => c !== id);
  topology.edges = topology.edges.filter(e => e.source !== id && e.target !== id);
  return topology;
}
const viewOf = e => e.closest('.region').dataset.region;

test('a focused map node keeps focus, in the same view, across polls', async () => {
  const h = await live();
  const old = h.nodeGroup(COGLET);
  old.focus();
  const view = viewOf(old);
  for (let i = 0; i < 2; i++) await nextPoll(h);
  const now = document.activeElement;
  assert.notEqual(now, old, 'the node was redrawn');
  assert.equal(now.dataset.node, COGLET);
  assert.equal(viewOf(now), view);
  assert.deepEqual(now.focusCalls, [{preventScroll: true}]);
});

test('a focused map node keeps focus when membership or session changes', async () => {
  for (const over of [{topology: without('hub.verifier')}, {session: 'session-2'}]) {
    const h = await live();
    h.nodeGroup(COGLET).focus();
    await nextPoll(h, over);
    assert.equal(document.activeElement.dataset.node, COGLET);
  }
});

test('a removed map node takes no focus', async () => {
  const h = await live();
  h.nodeGroup('hub.verifier').focus();
  await nextPoll(h, {topology: without('hub.verifier')});
  assert.equal(document.activeElement, document.body);
});

test('the focused tail button keeps focus across polls and through a read', async () => {
  const h = await live();
  tailButton(h).focus();
  const held = tailButton(h);
  for (let i = 0; i < 2; i++) await nextPoll(h);
  assert.equal(document.activeElement, held, 'an unchanged poll leaves the button in place');
  await nextPoll(h, {topology: relabelled()});
  assert.notEqual(tailButton(h), held, 'a changed node redraws the button');
  assert.equal(document.activeElement, tailButton(h));
  assert.deepEqual(tailButton(h).focusCalls, [{preventScroll: true}]);
  tailButton(h).onclick(); await h.tick();
  await nextPoll(h);
  assert.equal(document.activeElement, tailButton(h), 'focus held while the read is in flight');
  assert.equal(tailButton(h).getAttribute('aria-disabled'), 'true');
  tailButton(h).onclick(); await h.tick();
  assert.equal(tailRequests(h), 1);
  h.respond('/tail', tailBody()); await h.tick();
  assert.equal(document.activeElement, tailButton(h));
  assert.equal(tailButton(h).getAttribute('aria-disabled'), 'false');
});

test('a removed tail button takes no focus', async () => {
  const h = await live();
  tailButton(h).focus();
  await nextPoll(h, {tail_enabled: false});
  assert.equal(document.activeElement, document.body);
});

test('button focus does not carry over to another node', async () => {
  const h = await live();
  tailButton(h).focus();
  h.nodeGroup('hub.memory').listeners.click[0]({stopPropagation() {}});
  assert.equal(h.text('detail-title'), 'Memory');
  assert.equal(document.activeElement, document.body);
});

test('focus elsewhere is left alone by polls and tail replies', async () => {
  for (const id of ['fit', 'query']) {
    const h = await live();
    tailButton(h).onclick(); await h.tick();
    h.byId(id).focus();
    await nextPoll(h);
    h.respond('/tail', tailBody()); await h.tick();
    await nextPoll(h, {topology: without('hub.verifier')});
    assert.equal(document.activeElement, h.byId(id));
  }
});

const details = h => [...h.byId('details').children];
function sameElements(h, before) {
  const now = details(h);
  assert.equal(now.length, before.length);
  now.forEach((e, i) => assert.equal(e, before[i]));
}

test('an unchanged poll keeps the inspector elements, so selected text survives', async () => {
  const h = await live();
  // Writing a title's textContent, even unchanged, drops a selection in it.
  const heading = h.byId('detail-title');
  let text = heading.textContent, writes = 0;
  Object.defineProperty(heading, 'textContent', {get: () => text, set: v => { writes++; text = v; }});
  const before = details(h);
  for (let i = 0; i < 2; i++) await nextPoll(h);
  sameElements(h, before);
  assert.equal(writes, 0);
  // Clicking the node that is already shown changes nothing either.
  h.nodeGroup(COGLET).listeners.click[0]({stopPropagation() {}});
  sameElements(h, before);
});

test('a changed state, title or log tail updates the inspector', async () => {
  const h = await live();
  let before = details(h);
  const redrawn = () => {
    assert.notEqual(details(h).at(-1), before.at(-1));
    before = details(h);
  };
  const topology = relabelled({state: {step: '2'}});
  await nextPoll(h, {topology});
  redrawn();
  assert.ok(logs(h).some(t => t.includes('"step": "2"')));
  await nextPoll(h, {topology: relabelled()});
  redrawn();
  assert.equal(h.text('detail-title'), 'Router, renamed');
  for (const [chunk, offset] of [['one\n', '4'], ['two\n', '8']]) {
    tailButton(h).onclick(); await h.tick();
    redrawn(); // busy
    h.respond('/tail', tailBody({hex: hex(chunk), next_offset: offset})); await h.tick();
    redrawn();
    assert.ok(logs(h).some(t => t.endsWith(chunk)));
    await nextPoll(h, {topology: relabelled()});
    sameElements(h, before);
  }
  await nextPoll(h, {topology: relabelled(), tail_enabled: false});
  assert.equal(tailButton(h), undefined);
});

test('text stays selectable during a read after focus left the tail button', async () => {
  const h = await live();
  tailButton(h).focus();
  tailButton(h).onclick(); await h.tick();
  h.byId('fit').focus(); // as selecting text in the inspector would
  const before = details(h);
  await nextPoll(h);
  sameElements(h, before);
});

test('another node or a new session draws the inspector again', async () => {
  const h = await live();
  const before = details(h);
  await nextPoll(h, {session: 'session-2'});
  assert.equal(details(h).length, 0);
  await select(h);
  assert.equal(details(h).length, before.length);
  assert.notEqual(details(h).at(-1), before.at(-1));
  h.nodeGroup('hub.memory').listeners.click[0]({stopPropagation() {}});
  assert.ok(logs(h)[0].includes('hub.memory'));
});

// ---- (8) a changed node set within one session is applied in place -----------
const SURFACE = 'surface:' + 'a'.repeat(64);
// The demo topology plus one surface source, with an optional default view for it.
function withSurface({view = false} = {}) {
  const topology = structuredClone(demo);
  topology.nodes.push({id: SURFACE, kind: 'surface', label: 'surface:aaaa', children: [], position: {x: 40, y: 230}});
  for (const n of topology.nodes) if (n.id === 'hub' || n.id === 'cogent') n.children.push(SURFACE);
  if (view) topology.layout.regions.push({id: 'view-new-1', node: SURFACE, x: 35, y: 45});
  return topology;
}
const views = h => h.byId('plane').children;
const viewIds = h => views(h).map(r => r.getAttribute('data-region'));
const shows = h => views(h).map(r => r.getAttribute('aria-label'));
const click = e => e.listeners.click[0]({stopPropagation() {}});
const openInterior = (h, id) => h.nodeGroup(id).listeners.dblclick[0]({stopPropagation() {}});
const closeView = (h, id) => views(h).find(r => r.getAttribute('data-region') === id).children[0].children[3].onclick();
async function captureTail(h, id, text) {
  click(h.nodeGroup(id));
  tailButton(h).onclick(); await h.tick();
  h.respond('/tail', tailBody({target: id, hex: hex(text)})); await h.tick();
}
const logs = h => h.byId('details').children.filter(c => c.tag === 'pre').map(c => c.textContent);
// Starts a component drag and leaves the pointer down, 40px right and 30px down.
function startDrag(h, id) {
  globalThis.DOMPoint = class { constructor(x, y) { this.x = x; this.y = y; } matrixTransform() { return this; } };
  const g = h.nodeGroup(id);
  Object.assign(g, {ownerSVGElement: {getScreenCTM: () => ({inverse: () => null})}, hasPointerCapture: () => false});
  g.listeners.pointerdown[0]({button: 0, pointerId: 1, clientX: 0, clientY: 0, stopPropagation() {}});
  g.onpointermove({pointerId: 1, clientX: 40, clientY: 30});
  return g;
}

test('a node added in the same session keeps views, moves, zoom/pan, inspector, search and tail', async () => {
  const h = await live();
  openInterior(h, 'hub');
  closeView(h, 'view-mac');
  startDrag(h, COGLET).onpointerup({pointerId: 1});
  await captureTail(h, COGLET, 'kept\n');
  h.byId('plus').onclick();
  h.byId('query').value = 'router';
  const before = {views: viewIds(h), plane: h.byId('plane').style.transform,
    node: h.nodeGroup(COGLET).getAttribute('transform'), elements: [...views(h)]};
  await nextPoll(h, {topology: withSurface()});
  assert.ok(h.nodeGroup(SURFACE), 'the new node is drawn');
  assert.deepEqual(viewIds(h), before.views, 'opened views stay, the closed one stays closed');
  views(h).forEach((v, i) => assert.equal(v, before.elements[i]));
  assert.equal(h.byId('plane').style.transform, before.plane);
  assert.equal(h.nodeGroup(COGLET).getAttribute('transform'), before.node);
  assert.equal(h.byId('query').value, 'router');
  assert.equal(h.byId('inspector').hidden, false);
  assert.equal(h.text('detail-title'), 'Router / attention');
  assert.ok(logs(h).includes('kept\n'));
  assert.equal(buttonLabel(h), 'Read next log tail');
});

test('a new node with a default view gets one, under a free id and clear of open views', async () => {
  const h = await live();
  openInterior(h, 'hub'); // takes the id the new default view asks for
  const before = viewIds(h), plane = h.byId('plane').style.transform;
  await nextPoll(h, {topology: withSurface({view: true})});
  assert.deepEqual(viewIds(h).slice(0, -1), before);
  assert.equal(shows(h).at(-1), 'surface:aaaa interior');
  assert.equal(new Set(viewIds(h)).size, viewIds(h).length);
  assert.ok(parseInt(views(h).at(-1).style.left, 10) >= 835 + 700);
  assert.equal(h.byId('plane').style.transform, plane);
});

test('a removed node closes only its views and drops only its inspector and tail', async () => {
  const h = await live();
  openInterior(h, 'hub');
  openInterior(h, 'hub.runtime');
  openInterior(h, 'hub.verifier');
  await captureTail(h, COGLET, 'router log\n');
  await captureTail(h, 'hub.verifier', 'verifier log\n');
  const before = shows(h), plane = h.byId('plane').style.transform;
  assert.ok(before.includes('Verifier interior'));
  await nextPoll(h, {topology: without('hub.verifier')});
  assert.deepEqual(shows(h), before.filter(label => label !== 'Verifier interior'));
  assert.equal(h.byId('plane').style.transform, plane);
  assert.equal(h.byId('inspector').hidden, true);
  assert.equal(h.text('detail-title'), '');
  assert.equal(h.byId('details').children.length, 0);
  click(h.nodeGroup(COGLET));
  assert.ok(logs(h).includes('router log\n'), 'the surviving tail is kept');
  await nextPoll(h);
  click(h.nodeGroup('hub.verifier'));
  assert.equal(buttonLabel(h), 'Read log tail', 'the removed tail does not come back');
});

test('a tail reply for a node removed while it was read is dropped', async () => {
  const h = await live();
  tailButton(h).onclick(); await h.tick();
  await nextPoll(h, {topology: without(COGLET)});
  h.respond('/tail', tailBody()); await h.tick();
  await nextPoll(h);
  await select(h);
  assert.equal(buttonLabel(h), 'Read log tail');
});

test('open search results drop a removed node and keep the query', async () => {
  const h = await live();
  Object.assign(h.byId('search-dialog'), {open: true});
  h.byId('query').value = 'verifier';
  h.byId('query').oninput();
  assert.equal(h.byId('results').children[0].tag, 'button');
  await nextPoll(h, {topology: without('hub.verifier')});
  assert.equal(h.byId('query').value, 'verifier');
  assert.deepEqual(h.byId('results').children.map(c => c.textContent), ['No matching objects']);
});

test('a changed node set waits for an active component drag to end', async () => {
  const h = await live();
  const g = startDrag(h, COGLET);
  await nextPoll(h, {topology: withSurface()});
  assert.equal(h.nodeGroup(COGLET), g);
  assert.equal(h.nodeGroup(SURFACE), undefined);
  const moved = g.getAttribute('transform');
  g.onpointerup({pointerId: 1});
  await nextPoll(h, {topology: withSurface()});
  assert.ok(h.nodeGroup(SURFACE));
  assert.equal(h.nodeGroup(COGLET).getAttribute('transform'), moved);
});

test('a new session with a changed node set still clears views, inspector, search, moves and tail', async () => {
  const h = await live();
  const defaults = viewIds(h).length;
  openInterior(h, 'hub');
  const original = h.nodeGroup(COGLET).getAttribute('transform');
  startDrag(h, COGLET).onpointerup({pointerId: 1});
  await captureTail(h, COGLET, 'old\n');
  h.byId('query').value = 'router';
  await nextPoll(h, {session: 'session-2', topology: withSurface()});
  assert.ok(viewIds(h).length <= defaults);
  assert.ok(!shows(h).includes('Hub interior'));
  assert.equal(h.byId('inspector').hidden, true);
  assert.equal(h.byId('query').value, '');
  assert.equal(h.nodeGroup(COGLET).getAttribute('transform'), original);
  await select(h);
  assert.equal(buttonLabel(h), 'Read log tail');
});

test('a new surface does not land on a surviving one when the source reorders cells', async () => {
  const ids = ['b', 'c', 'd'].map(x => 'surface:' + x.repeat(64));
  // Places are by order among the retained surfaces, as live.py assigns them.
  const cells = [{x: 450, y: 300}, {x: 240, y: 300}];
  const surfaces = (...list) => {
    const topology = structuredClone(demo);
    list.forEach((id, i) => {
      topology.nodes.push({id, kind: 'surface', label: id.slice(0, 12), children: [], position: {...cells[i]}});
      topology.nodes.find(n => n.id === 'hub').children.push(id);
    });
    return {topology};
  };
  const h = await live(surfaces(ids[0], ids[1]));
  openInterior(h, 'hub');
  const at = id => h.nodeGroup(id).getAttribute('transform');
  const kept = at(ids[1]);
  await nextPoll(h, surfaces(ids[1], ids[2]));
  assert.equal(at(ids[1]), kept);
  assert.equal(at(ids[2]), 'translate(450 300)');
});

test('the traffic view does not move a new surface onto another of its device', async () => {
  const [a, b, c] = ['b', 'c', 'd'].map(x => 'surface:' + x.repeat(64));
  const cells = [{x: 450, y: 300}, {x: 240, y: 300}];
  // As live.py sends it: each device places its own surfaces, and a later traffic
  // assembly lists those of all devices, which share the cells.
  const devices = owned => {
    const topology = without('mac.io');
    const all = Object.entries(owned).flatMap(([device, ids]) => ids.map((id, i) => {
      topology.nodes.push({id, kind: 'surface', label: id.slice(0, 12), children: [], position: {...cells[i]}});
      topology.nodes.find(n => n.id === device).children.push(id);
      return id;
    }));
    topology.nodes.push({id: 'traffic', kind: 'assembly', label: 'Observed traffic', children: all, position: {x: 30, y: 320}});
    topology.nodes.find(n => n.id === 'world').children.push('traffic');
    return {topology};
  };
  const h = await live(devices({hub: [a]}));
  await nextPoll(h, devices({hub: [a], mac: [b, c]}));
  openInterior(h, 'mac');
  assert.equal(h.nodeGroup(b).getAttribute('transform'), 'translate(450 300)');
  assert.equal(h.nodeGroup(c).getAttribute('transform'), 'translate(240 300)');
});

// The demo topology with surfaces placed per device by order, as live.py places them.
function withOwned(owned) {
  const topology = without('mac.io');
  topology.nodes = topology.nodes.filter(n => n.id !== 'hub.io');
  for (const n of topology.nodes) n.children = n.children.filter(c => c !== 'hub.io');
  topology.edges = topology.edges.filter(e => e.source !== 'hub.io' && e.target !== 'hub.io');
  for (const [device, ids] of Object.entries(owned)) ids.forEach((id, i) => {
    topology.nodes.push({id, kind: 'surface', label: id.slice(0, 12), children: [], position: {x: 450 - 210 * i, y: 300}});
    topology.nodes.find(n => n.id === device).children.push(id);
  });
  return {topology};
}

test('a surface that moves to another device does not hide a card there', async () => {
  const [a, b] = ['b', 'c'].map(x => 'surface:' + x.repeat(64));
  const h = await live(withOwned({hub: [a], mac: [b]}));
  openInterior(h, 'hub');
  const at = id => h.nodeGroup(id).getAttribute('transform');
  assert.equal(at(a), 'translate(450 300)');
  await nextPoll(h, withOwned({hub: [a, b]}));
  assert.equal(at(a), 'translate(450 300)');
  assert.equal(at(b), 'translate(240 300)');
});

test('a re-homed surface takes its new device\'s place, not its old one', async () => {
  const [a, b] = ['b', 'c'].map(x => 'surface:' + x.repeat(64));
  const h = await live(withOwned({mac: [a, b]}));
  openInterior(h, 'mac');
  assert.equal(h.nodeGroup(b).getAttribute('transform'), 'translate(240 300)');
  await nextPoll(h, withOwned({mac: [a], hub: [b]}));
  openInterior(h, 'hub');
  assert.equal(h.nodeGroup(b).getAttribute('transform'), 'translate(450 300)');
});

test('a new coglet does not land on a surviving one when the source reorders them', async () => {
  const places = [{x: 30, y: 45}, {x: 240, y: 45}];
  const runtime = (...ids) => {
    const topology = without('phone.voice');
    topology.nodes = topology.nodes.filter(n => n.id !== 'phone.avatar');
    topology.edges = topology.edges.filter(e => e.source !== 'phone.avatar' && e.target !== 'phone.avatar');
    const host = topology.nodes.find(n => n.id === 'phone.runtime');
    host.children = [...ids];
    ids.forEach((id, i) => topology.nodes.push({id, kind: 'coglet', label: id, children: [], position: {...places[i]}}));
    return {topology};
  };
  const h = await live(runtime('late.b'));
  openInterior(h, 'phone');
  openInterior(h, 'phone.runtime');
  const at = id => h.nodeGroup(id).getAttribute('transform');
  const kept = at('late.b');
  await nextPoll(h, runtime('late.a', 'late.b'));
  assert.equal(at('late.b'), kept);
  assert.equal(at('late.a'), 'translate(240 45)');
});

// ---- paused and faulted coglets ----------------------------------------------
test('paused and faulted show on the card, tooltip and accessible text; export stays valid', async () => {
  const reports = {
    'phone.voice': {state: 'faulted'}, 'phone.avatar': {state: 'paused'},
    'dog.motion': 'unknown: fresh health not available',
  };
  const topology = structuredClone(demo);
  for (const n of topology.nodes) if (n.id in reports) Object.assign(n, {status: 'unknown', state: reports[n.id]});
  const h = await live({topology});
  const card = id => {
    const g = h.nodeGroup(id), seen = {classes: g.getAttribute('class').split(' '), name: g.getAttribute('aria-label')};
    walk(g, e => {
      if (e.tag === 'title') seen.tooltip = e.textContent;
      else if (e.textContent?.startsWith('EXEC')) seen.exec = e.textContent;
    });
    return seen;
  };
  for (const runtime of ['phone.runtime', 'dog.runtime']) {
    openInterior(h, runtime.split('.')[0]);
    openInterior(h, runtime);
  }
  for (const [id, word] of [['phone.voice', 'faulted'], ['phone.avatar', 'paused']]) {
    const {classes, name, tooltip, exec} = card(id);
    assert.equal(exec, `EXEC \u00b7 ${word}`);
    assert.ok(classes.includes(word));
    assert.ok(name.endsWith(` \u00b7 ${word}`));
    assert.ok(tooltip.includes(`\u00b7 ${word}\n`));
  }
  assert.equal(card('dog.motion').exec, 'EXEC \u00b7 unknown');

  let blob;
  URL.createObjectURL = b => { blob = b; return 'blob:test'; };
  URL.revokeObjectURL = () => {};
  h.byId('export').onclick();
  const exported = parseTopology(await blob.text()).nodes.find(n => n.id === 'phone.voice');
  assert.deepEqual([exported.status, exported.state], ['unknown', {state: 'faulted'}]);
});
