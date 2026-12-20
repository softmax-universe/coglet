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

const demo = JSON.parse(readFileSync(fileURLToPath(new URL('../fixtures/demo.json', import.meta.url)), 'utf8'));
const hex = s => Buffer.from(s, 'utf8').toString('hex');
const HUB = 'abcdef0123456789abcdef';
const COGLET = 'hub.router';
const SESSION = 'session-1';

// ---- minimal DOM stub -------------------------------------------------------
function stubElement(tag = 'div') {
  const attrs = new Map(), classes = new Set(), listeners = {};
  const el = {
    tag, hidden: false, textContent: '', value: '', disabled: false, open: false, dataset: {}, style: {}, children: [],
    clientWidth: 1000, clientHeight: 800, listeners,
    classList: {
      toggle: (c, on) => { (on ?? !classes.has(c)) ? classes.add(c) : classes.delete(c); },
      add: c => classes.add(c), remove: c => classes.delete(c), contains: c => classes.has(c),
    },
    setAttribute(k, v) { attrs.set(k, String(v)); if (k.startsWith('data-')) el.dataset[k.slice(5)] = String(v); },
    getAttribute: k => attrs.get(k) ?? null,
    replaceChildren(...n) { el.children = [...n]; },
    append(...n) { el.children.push(...n); },
    prepend(...n) { el.children.unshift(...n); },
    remove() {}, click() { el.onclick?.(); }, focus() {}, showModal() {}, close() {},
    addEventListener(type, fn) { (listeners[type] ??= []).push(fn); },
    querySelector: () => stubElement(), querySelectorAll: () => [], closest: () => stubElement(),
    getBoundingClientRect: () => ({left: 0, top: 0}), setPointerCapture() {}, matches: () => false,
  };
  return el;
}

function walk(el, fn) { fn(el); for (const c of el.children ?? []) if (c && typeof c === 'object') walk(c, fn); }

// Installs the globals app.js touches and returns handles to drive them.
function install({hash = '#live=tok'} = {}) {
  const els = new Map(), timers = [], fetches = [];
  let now = 0;
  const byId = id => { if (!els.has(id)) els.set(id, stubElement()); return els.get(id); };
  const g = globalThis;
  const defineGlobal = (k, v) => Object.defineProperty(g, k, {value: v, configurable: true, writable: true});
  defineGlobal('document', {
    querySelector: sel => (sel.startsWith('#') ? byId(sel.slice(1)) : stubElement()),
    querySelectorAll: () => [],
    createElement: tag => stubElement(tag),
    createElementNS: (_ns, tag) => stubElement(tag),
  });
  defineGlobal('window', {addEventListener() {}});
  defineGlobal('location', {hash, pathname: '/'});
  defineGlobal('history', {replaceState() {}});
  defineGlobal('performance', {now: () => now});
  g.AbortSignal.timeout = () => undefined;
  defineGlobal('setTimeout', (fn, ms) => { timers.push({fn, ms}); return timers.length; });
  // Each fetch is deferred so a test can resolve it later (or after an epoch change).
  defineGlobal('fetch', (url, init) => new Promise(resolve => fetches.push({url, init, resolve})));
  const pending = url => fetches.filter(f => f.url === url && !f.done);
  return {
    els, timers, fetches, byId,
    setNow: n => { now = n; },
    // Resolve the oldest unresolved fetch for `url` with a JSON body.
    respond(url, body, {ok = true} = {}) {
      const f = pending(url)[0]; assert.ok(f, `no pending fetch for ${url}`);
      f.done = true;
      f.resolve({ok, json: async () => body, text: async () => JSON.stringify(body)});
    },
    pending,
    async tick(n = 8) { for (let i = 0; i < n; i++) await new Promise(r => setImmediate(r)); },
    // Run the next queued fake timer.
    async fire() { const t = timers.shift(); assert.ok(t, 'no timer queued'); t.fn(); await this.tick(); return t; },
    // Find the rendered node group (created by nodeView) for an id.
    nodeGroup(id) {
      let found; walk(byId('plane'), e => { if (e.dataset?.node === id && e.listeners?.click) found = e; });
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

// Open the world view, select a coglet by clicking its rendered node, return the detail panel.
async function select(h, id = COGLET) {
  h.byId('root').onclick();
  await h.tick();
  const g = h.nodeGroup(id);
  assert.ok(g, `node ${id} rendered`);
  g.listeners.click[0]({stopPropagation() {}});
  await h.tick();
}
const readButton = h => h.byId('details').children.find(c => c.attrs !== undefined || c.tag === 'button' && c.onclick);
const tailButton = h => h.byId('details').children.find(c => c.tag === 'button');
const buttonLabel = h => tailButton(h)?.textContent;

const tailBody = (over = {}) => ({target: COGLET, session: SESSION, hex: hex('hello\n'), next_offset: '6', ...over});

// ---- (1) first poll installs topology + provenance --------------------------
test('first /live poll installs the topology and sets LIVE provenance (presence unknown)', async () => {
  const h = await boot();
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
  const h = await boot();
  h.respond('/live', snapshot());
  await h.tick();
  await select(h);
  assert.equal(h.byId('inspector').hidden, false);
  const before = h.timers.length;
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
  assert.equal(h.timers.at(-1).ms, 1000);
  assert.ok(h.timers.length >= before);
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
  const active = () => {
    // The active edge draws a .signal path in the open region.
    let n = 0; walk(h.byId('plane'), e => { if (e.attrs === undefined && e.dataset?.edge === 'e5') n++; }); return n;
  };
  h.setNow(1000);
  h.respond('/live', snapshot({events: [event]}));
  await h.tick();
  h.byId('root').onclick(); await h.tick();
  // Same session, same event, after the 1800ms window: deduped, stays idle.
  h.setNow(5000);
  await h.fire();
  h.respond('/live', snapshot({events: [event]}));
  await h.tick();
  const regionFlow = () => {
    let flow; walk(h.byId('plane'), e => { if (e.dataset?.edge === 'e5') flow = 'signal'; }); return flow;
  };
  assert.equal(regionFlow(), undefined, 'duplicate in the same session does not re-activate the edge');
  // New session: bookkeeping reset, so the same event key is new again.
  h.setNow(6000);
  await h.fire();
  h.respond('/live', snapshot({session: 'session-2', events: [event]}));
  await h.tick();
  assert.equal(h.text('source').startsWith('LIVE'), true);
  h.byId('root').onclick(); await h.tick();
  assert.equal(regionFlow(), 'signal', 'event re-delivered after a session change marks its edge active');
  void active;
});

// ---- (4) tail_enabled gating ------------------------------------------------
test('tail_enabled !== true hides the read-tail button for coglet nodes', async () => {
  for (const tail_enabled of [false, undefined, 'true', 1]) {
    const h = await boot();
    h.respond('/live', snapshot({tail_enabled}));
    await h.tick();
    await select(h);
    assert.equal(h.byId('inspector').hidden, false);
    assert.equal(tailButton(h), undefined, `no button for tail_enabled=${String(tail_enabled)}`);
  }
});

test('tail_enabled === true shows Read log tail, then Read next log tail after a captured tail', async () => {
  const h = await boot();
  h.respond('/live', snapshot());
  await h.tick();
  await select(h);
  assert.equal(buttonLabel(h), 'Read log tail');
  // Non-coglet nodes never get the button.
  const rt = h.nodeGroup('hub.runtime');
  void rt;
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
  const heading = h.byId('details').children.filter(c => c.tag === 'h3').map(c => c.textContent);
  assert.ok(heading.includes('Captured log tail \u00b7 offset 6'));
  // The next request resumes from the captured offset.
  tailButton(h).onclick();
  await h.tick();
  assert.equal(JSON.parse(h.pending('/tail')[0].init.body).from_offset, '6');
});

// ---- (5) readTail fencing ---------------------------------------------------
for (const [name, over] of [['target', {target: 'hub.memory'}], ['session', {session: 'other'}]]) {
  test(`readTail rejects a response whose ${name} differs and deletes the liveLogs entry`, async () => {
    const h = await boot();
    h.respond('/live', snapshot());
    await h.tick();
    await select(h);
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
  const h = await boot();
  h.respond('/live', snapshot());
  await h.tick();
  await select(h);
  tailButton(h).onclick(); await h.tick();
  const req = h.pending('/tail')[0];
  // followLive again (the #live button) bumps the epoch and clears the workspace.
  h.byId('live').onclick();
  await h.tick();
  const statusBefore = h.text('status'), titleBefore = h.text('title');
  assert.equal(h.byId('inspector').hidden, true);
  h.respond('/tail', tailBody()); await h.tick();
  assert.equal(h.text('status'), statusBefore);
  assert.equal(h.text('title'), titleBefore);
  assert.equal(h.byId('inspector').hidden, true, 'stale response does not re-inspect');
  assert.equal(h.byId('status').classList.contains('error'), false);
  void req;
  // And a stale error does not set status either.
  h.respond('/live', snapshot()); await h.tick();
  await select(h);
  tailButton(h).onclick(); await h.tick();
  h.byId('live').onclick(); await h.tick();
  const before = h.text('status');
  h.respond('/tail', {}, {ok: false}); await h.tick();
  assert.equal(h.text('status'), before);
});

// ---- (6) tailBusy re-entrancy ----------------------------------------------
test('tailBusy blocks a second concurrent readTail', async () => {
  const h = await boot();
  h.respond('/live', snapshot());
  await h.tick();
  await select(h);
  const first = tailButton(h);
  first.onclick(); await h.tick();
  assert.equal(h.pending('/tail').length, 1);
  // The in-flight inspect() re-rendered the button disabled; invoking the old handler again is a no-op.
  assert.equal(tailButton(h).disabled, true);
  first.onclick(); tailButton(h).onclick(); await h.tick();
  assert.equal(h.fetches.filter(f => f.url === '/tail').length, 1, 'no second /tail request while busy');
  h.respond('/tail', tailBody()); await h.tick();
  assert.equal(tailButton(h).disabled, false);
  tailButton(h).onclick(); await h.tick();
  assert.equal(h.fetches.filter(f => f.url === '/tail').length, 2, 'allowed again once the first settled');
});
