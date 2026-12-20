// Run from the repo root: node --test tools/console/tests/*.test.mjs
//
// Pins the static (non-live) toolbar controls in app.js: reload(), #file import,
// #export, #presence and search(). Test-only: app.js and model.js are imported
// unmodified. Harness is a trimmed copy of live_controller.test.mjs (stub DOM +
// deferred fetch + fake setTimeout queue), extended with a File stub, Blob /
// URL.createObjectURL recorders, a stateful <dialog> and an anchor-click recorder.
//
// The hash deliberately has no `#live=` token, so followLive() is not started; the
// module's top-level `reload()` DOES run at import and issues the first /topology
// fetch, which each case resolves (or leaves pending) explicitly.
//
// Where current behavior looks like a defect it is pinned and flagged with
// "PINNED DEFECT" so a future fix has to update the test knowingly.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

const demoText = readFileSync(fileURLToPath(new URL('../fixtures/demo.json', import.meta.url)), 'utf8');
const demo = JSON.parse(demoText);
const MAX_BYTES = 1000000;

// ---- minimal DOM stub -------------------------------------------------------
function stubElement(tag = 'div') {
  const attrs = new Map(), classes = new Set(), listeners = {};
  const el = {
    tag, hidden: false, textContent: '', value: '', disabled: false, open: false, dataset: {}, style: {}, children: [],
    clientWidth: 1000, clientHeight: 800, listeners, files: undefined,
    classList: {
      toggle: (c, on) => { ((on ?? !classes.has(c)) ? classes.add(c) : classes.delete(c)); },
      add: c => classes.add(c), remove: c => classes.delete(c), contains: c => classes.has(c),
    },
    setAttribute(k, v) { attrs.set(k, String(v)); if (k.startsWith('data-')) el.dataset[k.slice(5)] = String(v); },
    getAttribute: k => attrs.get(k) ?? null,
    replaceChildren(...n) { el.children = [...n]; },
    append(...n) { el.children.push(...n); },
    prepend(...n) { el.children.unshift(...n); },
    remove() {}, click() { el.onclick?.(); }, focus() {},
    showModal() { el.open = true; }, close() { el.open = false; },
    addEventListener(type, fn) { (listeners[type] ??= []).push(fn); },
    querySelector: sel => el.children.find(c => c.tag === sel) ?? stubElement(),
    querySelectorAll: () => [], closest: () => stubElement(),
    getBoundingClientRect: () => ({left: 0, top: 0}), setPointerCapture() {}, matches: () => false,
  };
  return el;
}

// Installs the globals app.js touches. Globals are not restored: node --test runs
// each test file in its own process.
function install({hash = ''} = {}) {
  const els = new Map(), timers = [], fetches = [], blobs = [], anchors = [], revoked = [], created = [];
  const byId = id => { if (!els.has(id)) els.set(id, stubElement()); return els.get(id); };
  const defineGlobal = (k, v) => Object.defineProperty(globalThis, k, {value: v, configurable: true, writable: true});
  const keydown = [];
  defineGlobal('document', {
    // `#results button` resolves to the first rendered result button.
    querySelector: sel => {
      if (sel === 'dialog[open]') return byId('search-dialog').open ? byId('search-dialog') : null;
      if (sel === '#results button') return byId('results').children.find(c => c.tag === 'button') ?? null;
      return sel.startsWith('#') ? byId(sel.slice(1)) : stubElement();
    },
    querySelectorAll: sel => (sel === 'dialog[open]' ? [byId('search-dialog')].filter(d => d.open) : []),
    createElement: tag => {
      const e = stubElement(tag);
      if (tag === 'a') { e.click = () => anchors.push({href: e.getAttribute('href'), download: e.getAttribute('download')}); }
      return e;
    },
    createElementNS: (_ns, tag) => stubElement(tag),
  });
  defineGlobal('window', {addEventListener: (type, fn) => { if (type === 'keydown') keydown.push(fn); }});
  defineGlobal('location', {hash, pathname: '/'});
  defineGlobal('history', {replaceState() {}});
  defineGlobal('performance', {now: () => 0});
  // Blob recorder: keeps the exact text handed to the constructor.
  defineGlobal('Blob', class { constructor(parts, opts) { this.text = parts.join(''); this.type = opts?.type; blobs.push(this); } });
  globalThis.URL.createObjectURL = blob => { const url = `blob:test/${created.length}`; created.push({url, blob}); return url; };
  globalThis.URL.revokeObjectURL = url => { revoked.push(url); };
  defineGlobal('setTimeout', (fn, ms) => { timers.push({fn, ms}); return timers.length; });
  defineGlobal('fetch', (url, init) => new Promise(resolve => fetches.push({url, init, resolve})));
  const pending = url => fetches.filter(f => f.url === url && !f.done);
  return {
    byId, timers, fetches, pending, blobs, anchors, revoked, created, keydown,
    // Resolve the oldest unresolved fetch for `url` with a text body (JSON-encode objects).
    respond(url, body, {ok = true} = {}) {
      const f = pending(url)[0]; assert.ok(f, `no pending fetch for ${url}`);
      f.done = true;
      const raw = typeof body === 'string' ? body : JSON.stringify(body);
      f.resolve({ok, text: async () => raw, json: async () => JSON.parse(raw)});
    },
    async tick(n = 8) { for (let i = 0; i < n; i++) await new Promise(r => setImmediate(r)); },
    text: id => byId(id).textContent,
    isError: () => byId('status').classList.contains('error'),
  };
}

let caseNo = 0;
// Boots app.js; the import-time reload() leaves one /topology fetch pending.
async function boot() {
  const h = install();
  await import(`../app.js?case=${++caseNo}`);
  await h.tick();
  assert.equal(h.pending('/topology').length, 1, 'import-time reload() issued one /topology fetch');
  return h;
}
// Boot and install the demo topology through the real reload() path.
async function bootDemo() {
  const h = await boot();
  h.respond('/topology', demoText);
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
  return h;
}

// A File stub: only size, name and text() are used by app.js.
const file = (name, text, size = Buffer.byteLength(text)) => ({name, size, text: async () => text});
// Drives the #file onchange handler like the browser would.
async function importFile(h, f) {
  const target = {files: [f], value: 'C:\\fakepath\\' + f.name};
  const done = h.byId('file').onchange({target});
  await done;
  await h.tick();
  return target;
}
// Compact document that fits MAX_BYTES but whose 2-space pretty form does not
// (same padding as test_console.py test_source_response_preserves_valid_compact_unicode_bytes).
function paddedDemo() {
  // Many short strings: compact stays under the cap, but each array element gains
  // newline + indentation when pretty-printed, pushing the 2-space form over it.
  const d = structuredClone(demo);
  d.padding = [];
  const row = () => Array.from({length: 150}, () => 'a'.repeat(100));
  // Add rows while the next one still leaves >= 3000 bytes of compact headroom.
  while (bytes(JSON.stringify(d)) + bytes(JSON.stringify(row())) + 1 <= MAX_BYTES - 3000) d.padding.push(row());
  return d;
}
const bytes = s => Buffer.byteLength(s, 'utf8');

// ---- (1) reload() ------------------------------------------------------------
test('reload(): ok /topology installs demo.json with SOURCE FILE provenance and design mode', async () => {
  const h = await boot();
  // In-flight state before the response lands.
  assert.equal(h.text('source'), 'Loading source\u2026');
  assert.equal(h.text('status'), 'Reading startup topology\u2026');
  assert.deepEqual(h.pending('/topology')[0].init, {cache: 'no-store'});
  h.respond('/topology', demoText);
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
  assert.equal(h.text('mode'), 'LOCAL DESIGN \u00b7 SYNTHETIC DATA');
  assert.equal(h.text('title'), demo.title ?? 'Topology workspace');
  assert.match(h.text('status'), new RegExp(`^${demo.nodes.length} objects \u00b7 ${demo.edges.length} synthetic edges`));
  assert.equal(h.isError(), false);
  // layout.regions were materialized into the plane.
  assert.equal(h.byId('plane').children.length, demo.layout.regions.length);
});

test('reload(): non-ok with {error} body reports SOURCE ERROR and an error status', async () => {
  const h = await boot();
  h.respond('/topology', {error: 'x'}, {ok: false});
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE ERROR \u00b7 empty workspace');
  assert.equal(h.text('status'), 'Not loaded: x');
  assert.equal(h.isError(), true);
  assert.equal(h.text('title'), 'No topology loaded');
  assert.equal(h.byId('plane').children.length, 0);
});

test('reload(): non-ok body without an error field falls back to "Source unavailable"', async () => {
  const h = await boot();
  h.respond('/topology', {}, {ok: false});
  await h.tick();
  assert.equal(h.text('status'), 'Not loaded: Source unavailable');
  assert.equal(h.isError(), true);
});

test('reload(): a second reload issued before the first resolves wins (stale first response dropped)', async () => {
  const h = await boot();
  h.byId('reload').onclick(); // second reload; the import-time one is now stale
  await h.tick();
  assert.equal(h.pending('/topology').length, 2);
  // Second response lands first and installs.
  h.fetches[1].done = true;
  h.fetches[1].resolve({ok: true, text: async () => demoText});
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
  const titleAfterSecond = h.text('title');
  // The stale first response is an error; it must be dropped, not clobber the workspace.
  h.fetches[0].done = true;
  h.fetches[0].resolve({ok: false, text: async () => JSON.stringify({error: 'stale'})});
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
  assert.equal(h.text('title'), titleAfterSecond);
  assert.equal(h.isError(), false);
  assert.doesNotMatch(h.text('status'), /stale/);
});

test('reload(): a stale first response that is ok is also dropped (no double install)', async () => {
  const h = await boot();
  h.byId('reload').onclick();
  await h.tick();
  const planeBefore = h.byId('plane').children.length;
  h.fetches[0].done = true; // stale, ok
  h.fetches[0].resolve({ok: true, text: async () => demoText});
  await h.tick();
  assert.equal(h.text('source'), 'Loading source\u2026', 'stale ok response did not install');
  assert.equal(h.byId('plane').children.length, planeBefore);
  h.fetches[1].done = true;
  h.fetches[1].resolve({ok: true, text: async () => demoText});
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
});

// ---- (2) #file import --------------------------------------------------------
test('import: file over 1,000,000 bytes is rejected before reading', async () => {
  const h = await bootDemo();
  let read = false;
  const f = {name: 'big.json', size: MAX_BYTES + 1, text: async () => { read = true; return demoText; }};
  const target = await importFile(h, f);
  assert.equal(read, false, 'oversize file is not read');
  assert.equal(h.text('status'), 'Not imported: File exceeds 1,000,000 bytes');
  assert.equal(h.isError(), true);
  assert.equal(h.text('source'), 'IMPORT ERROR \u00b7 empty workspace');
  assert.equal(h.text('title'), 'No topology loaded');
  assert.equal(target.value, '', 'input reset on the error path');
});

test('import: a file of exactly 1,000,000 bytes passes the size gate (parse decides)', async () => {
  const h = await bootDemo();
  const target = await importFile(h, file('edge.json', demoText, MAX_BYTES));
  assert.equal(h.text('source'), 'IMPORTED \u00b7 edge.json');
  assert.equal(target.value, '');
});

test('import: invalid JSON text takes the same IMPORT ERROR path', async () => {
  const h = await bootDemo();
  const target = await importFile(h, file('bad.json', '{not json'));
  assert.equal(h.text('source'), 'IMPORT ERROR \u00b7 empty workspace');
  assert.match(h.text('status'), /^Not imported: /);
  assert.equal(h.isError(), true);
  assert.equal(h.text('title'), 'No topology loaded');
  assert.equal(target.value, '');
});

test('import: schema-invalid JSON is rejected with the validator message', async () => {
  const h = await bootDemo();
  const bad = structuredClone(demo); bad.schemaVersion = 2;
  await importFile(h, file('v2.json', JSON.stringify(bad)));
  assert.equal(h.text('status'), 'Not imported: schemaVersion must be 1');
  assert.equal(h.text('source'), 'IMPORT ERROR \u00b7 empty workspace');
});

test('import: valid file installs with IMPORTED provenance, design mode, and resets the input value', async () => {
  const h = await bootDemo();
  const target = await importFile(h, file('mine.json', demoText));
  assert.equal(h.text('source'), 'IMPORTED \u00b7 mine.json');
  assert.equal(h.text('mode'), 'LOCAL DESIGN \u00b7 SYNTHETIC DATA');
  assert.equal(h.isError(), false);
  assert.equal(target.value, '', 'success path resets e.target.value so the same file can be re-picked');
});

test('import: no file selected is a no-op (workspace untouched)', async () => {
  const h = await bootDemo();
  const before = h.text('source');
  await h.byId('file').onchange({target: {files: [], value: 'keep'}});
  assert.equal(h.text('source'), before);
});

test('import: #import button opens the file picker', async () => {
  const h = await bootDemo();
  let clicked = 0;
  h.byId('file').onclick = () => { clicked++; };
  h.byId('import').onclick();
  assert.equal(clicked, 1);
});

test('import: stale-epoch early return SKIPS the input value reset (PINNED DEFECT)', async () => {
  // PINNED DEFECT: `if(request!==epoch)return;` inside the try/catch returns from the
  // handler before the trailing `e.target.value=''`. When a newer reload/import
  // supersedes an in-flight import, the file input keeps its value, so re-picking the
  // same file will not fire `change`. Pinned as current behavior; do not "fix" here.
  const h = await bootDemo();
  let release;
  const slow = {name: 'slow.json', size: 10, text: () => new Promise(r => { release = r; })};
  const target = {files: [slow], value: 'C:\\fakepath\\slow.json'};
  const first = h.byId('file').onchange({target});
  await h.tick();
  h.byId('reload').onclick(); // supersedes the import
  await h.tick();
  release(demoText);
  await first;
  await h.tick();
  assert.equal(target.value, 'C:\\fakepath\\slow.json', 'value NOT reset on stale-epoch early return');
  assert.notEqual(h.text('source'), 'IMPORTED \u00b7 slow.json', 'stale import did not install');
});

test('import: a second import superseding a slow first drops the first result', async () => {
  const h = await bootDemo();
  let release;
  const slow = {name: 'slow.json', size: 10, text: () => new Promise(r => { release = r; })};
  const first = h.byId('file').onchange({target: {files: [slow], value: 'a'}});
  await h.tick();
  await importFile(h, file('fast.json', demoText));
  assert.equal(h.text('source'), 'IMPORTED \u00b7 fast.json');
  release('{garbage');
  await first;
  await h.tick();
  assert.equal(h.text('source'), 'IMPORTED \u00b7 fast.json', 'stale first (even an error) is dropped');
  assert.equal(h.isError(), false);
});

// ---- (3) #export -------------------------------------------------------------
test('export: nothing loaded -> error status and no Blob/download', async () => {
  const h = await boot(); // reload still pending: data is null
  h.byId('export').onclick();
  assert.equal(h.text('status'), 'Nothing loaded to export.');
  assert.equal(h.isError(), true);
  assert.equal(h.blobs.length, 0);
  assert.equal(h.anchors.length, 0);
  assert.equal(h.timers.length, 0);
});

test('export: nothing loaded after a failed reload -> same guard', async () => {
  const h = await boot();
  h.respond('/topology', {error: 'x'}, {ok: false});
  await h.tick();
  h.byId('export').onclick();
  assert.equal(h.text('status'), 'Nothing loaded to export.');
  assert.equal(h.isError(), true);
  assert.equal(h.blobs.length, 0);
});

test('export: demo loaded -> valid parseTopology JSON, regions without element, download name, 1000ms revoke', async () => {
  const {parseTopology} = await import('../model.js');
  const h = await bootDemo();
  h.byId('export').onclick();
  assert.equal(h.blobs.length, 1);
  assert.equal(h.blobs[0].type, 'application/json');
  const exported = parseTopology(h.blobs[0].text); // throws if invalid
  // Current regions as installed (ids/nodes/x/y/parent), never the DOM `element`.
  assert.deepEqual(exported.layout.regions, demo.layout.regions);
  assert.ok(exported.layout.regions.every(r => !('element' in r)));
  assert.equal(h.blobs[0].text, JSON.stringify(exported, null, 2), 'normal documents export pretty-printed');
  assert.deepEqual(h.anchors, [{href: 'blob:test/0', download: 'console-topology.json'}]);
  assert.equal(h.text('status'), 'Topology + layout exported. Source file unchanged.');
  assert.equal(h.isError(), false);
  // Revocation is deferred via a 1000ms timer, not run synchronously.
  assert.deepEqual(h.revoked, []);
  assert.equal(h.timers.length, 1);
  assert.equal(h.timers[0].ms, 1000);
  h.timers[0].fn();
  assert.deepEqual(h.revoked, ['blob:test/0']);
});

test('export: closing a view is reflected in the exported layout.regions', async () => {
  const {parseTopology} = await import('../model.js');
  const h = await bootDemo();
  // Close the last (leaf) region through its title-bar close button.
  const regions = h.byId('plane').children;
  const last = regions.at(-1);
  const close = last.children[0].children.find(c => c.tag === 'button');
  close.onclick();
  h.byId('export').onclick();
  const exported = parseTopology(h.blobs[0].text);
  assert.deepEqual(exported.layout.regions.map(r => r.id), demo.layout.regions.slice(0, -1).map(r => r.id));
});

test('export: pretty form over MAX_BYTES but compact within it is exported compact', async () => {
  const {parseTopology} = await import('../model.js');
  const d = paddedDemo();
  const compact = JSON.stringify(d), pretty = JSON.stringify(d, null, 2);
  assert.ok(bytes(compact) <= MAX_BYTES, `compact ${bytes(compact)} fits`);
  assert.ok(bytes(pretty) > MAX_BYTES, `pretty ${bytes(pretty)} does not`);
  const h = await boot();
  h.respond('/topology', compact);
  await h.tick();
  assert.equal(h.text('source'), 'SOURCE FILE \u00b7 reloaded');
  h.byId('export').onclick();
  assert.equal(h.blobs.length, 1);
  const out = h.blobs[0].text;
  assert.ok(bytes(out) <= MAX_BYTES);
  assert.equal(out, JSON.stringify(JSON.parse(out)), 'exported compact (no pretty whitespace)');
  assert.equal(parseTopology(out).padding.length, d.padding.length);
  assert.deepEqual(JSON.parse(out).padding, d.padding);
  assert.equal(h.anchors.length, 1);
  assert.equal(h.isError(), false);
});

test('export: a document that cannot fit even compact -> "Not exported:" error and no download (parse-before-download)', async () => {
  const {parseTopology} = await import('../model.js');
  const h = await bootDemo();
  // Import a document whose compact form is just under the cap. Exporting it with one
  // more open view adds a region object, which tips the compact snapshot over MAX_BYTES.
  const d = paddedDemo();
  let slack = MAX_BYTES - bytes(JSON.stringify(d));
  assert.ok(slack > 0, 'padded demo fits compactly');
  // Top up with ASCII strings (<=4096 chars each) until at most 20 bytes remain.
  while (slack > 20) { const n = Math.min(slack - 10, 4000); d.padding.push('a'.repeat(n)); slack = MAX_BYTES - bytes(JSON.stringify(d)); }
  const raw = JSON.stringify(d);
  assert.ok(bytes(raw) <= MAX_BYTES && MAX_BYTES - bytes(raw) <= 20);
  parseTopology(raw);
  await importFile(h, file('huge.json', raw));
  assert.equal(h.text('source'), 'IMPORTED \u00b7 huge.json');
  // Open one more view via search (dog.motion has no region in demo.json).
  h.byId('search-button').onclick();
  h.byId('query').value = 'dog.motion';
  h.byId('query').oninput();
  h.byId('results').children.find(c => c.tag === 'button').onclick();
  await h.tick();
  h.byId('export').onclick();
  assert.equal(h.blobs.length, 0, 'no Blob created when parse fails');
  assert.equal(h.anchors.length, 0, 'no download');
  assert.equal(h.timers.length, 0, 'no revoke timer scheduled');
  assert.equal(h.text('status'), 'Not exported: File exceeds 1,000,000 bytes \u00b7 close extra views or reduce the document, then retry.');
  assert.equal(h.isError(), true);
});

// ---- (4) #presence -----------------------------------------------------------
test('presence: click toggles aria-pressed, plane "off" class and the status text', async () => {
  const h = await bootDemo();
  const button = h.byId('presence'), plane = h.byId('plane');
  // The initial aria-pressed="true" lives in index.html; the stub starts unset, which
  // app.js treats as "not pressed", so the first click turns the overlay on.
  button.setAttribute('aria-pressed', 'true');
  button.onclick();
  assert.equal(button.getAttribute('aria-pressed'), 'false');
  assert.equal(plane.classList.contains('off'), true);
  assert.equal(h.text('status'), 'Presence overlay off \u00b7 execution and traffic unchanged');
  button.onclick();
  assert.equal(button.getAttribute('aria-pressed'), 'true');
  assert.equal(plane.classList.contains('off'), false);
  assert.equal(h.text('status'), 'Presence overlay on \u00b7 execution and traffic unchanged');
});

// ---- (5) search --------------------------------------------------------------
test('search(): opening resets the query and shows the dialog once; a second call while open is a no-op', async () => {
  const h = await bootDemo();
  const dialog = h.byId('search-dialog'), query = h.byId('query');
  let shown = 0;
  const showModal = dialog.showModal.bind(dialog);
  dialog.showModal = () => { shown++; showModal(); };
  query.value = 'stale text';
  h.byId('search-button').onclick();
  assert.equal(dialog.open, true);
  assert.equal(shown, 1);
  assert.equal(query.value, '', 'query reset on open');
  assert.equal(h.byId('results').children.length, demo.nodes.length, 'empty query lists every node');
  query.value = 'typed';
  h.byId('search-button').onclick(); // already open
  assert.equal(shown, 1, 'second call is a no-op');
  assert.equal(query.value, 'typed', 'second call did not reset the query');
});

test('search(): typing filters by label, kind and id; no match shows the empty message', async () => {
  const h = await bootDemo();
  h.byId('search-button').onclick();
  const query = h.byId('query'), results = h.byId('results');
  const type = v => { query.value = v; query.oninput(); };
  const labels = () => results.children.filter(c => c.tag === 'button').map(c => c.textContent);
  type('ROUTER'); // label, case-insensitive
  assert.deepEqual(labels(), ['Router / attention / coglet \u00b7 hub.router']);
  type('assembly'); // kind
  assert.deepEqual(labels(), ['Cogent / assembly \u00b7 cogent', 'Factory / assembly \u00b7 factory']);
  type('dog.mo'); // id
  assert.deepEqual(labels(), ['Motion / coglet \u00b7 dog.motion']);
  type('zzz-nothing');
  assert.deepEqual(labels(), []);
  assert.equal(results.children.length, 1);
  assert.equal(results.children[0].tag, 'p');
  assert.equal(results.children[0].textContent, 'No matching objects');
});

test('search(): with nothing loaded the results say "No topology loaded"', async () => {
  const h = await boot();
  h.byId('search-button').onclick();
  assert.equal(h.byId('results').children[0].textContent, 'No topology loaded');
});

test('search(): clicking a result closes the dialog, opens the view and inspects the node', async () => {
  const h = await bootDemo();
  h.byId('search-button').onclick();
  h.byId('query').value = 'dog.motion';
  h.byId('query').oninput();
  const [button] = h.byId('results').children;
  button.onclick();
  assert.equal(h.byId('search-dialog').open, false);
  assert.equal(h.byId('inspector').hidden, false);
  assert.equal(h.text('detail-title'), 'Motion');
});

test('search(): Enter in the query clicks the first result; other keys do not', async () => {
  const h = await bootDemo();
  h.byId('search-button').onclick();
  h.byId('query').value = 'dog.motion';
  h.byId('query').oninput();
  let prevented = 0;
  h.byId('query').onkeydown({key: 'a', preventDefault() { prevented++; }});
  assert.equal(h.byId('search-dialog').open, true);
  h.byId('query').onkeydown({key: 'Enter', preventDefault() { prevented++; }});
  assert.equal(prevented, 1);
  assert.equal(h.byId('search-dialog').open, false);
  assert.equal(h.text('detail-title'), 'Motion');
});

test('window keydown: "/" and Ctrl/Cmd+K open search; typing in an input or an open dialog is ignored; Escape closes', async () => {
  const h = await bootDemo();
  assert.equal(h.keydown.length, 1);
  const [onKey] = h.keydown, dialog = h.byId('search-dialog');
  const key = (k, over = {}) => { let prevented = false; onKey({key: k, target: {matches: () => false}, preventDefault() { prevented = true; }, ...over}); return prevented; };
  assert.equal(key('/'), true);
  assert.equal(dialog.open, true);
  key('Escape');
  assert.equal(dialog.open, false);
  assert.equal(h.byId('inspector').hidden, true);
  assert.equal(key('k', {ctrlKey: true}), true);
  assert.equal(dialog.open, true);
  key('Escape');
  assert.equal(key('K', {metaKey: true}), true);
  assert.equal(dialog.open, true);
  key('Escape');
  // Focus in an input: shortcut ignored.
  assert.equal(key('/', {target: {matches: () => true}}), false);
  assert.equal(dialog.open, false);
  // Dialog already open: "/" is ignored (no preventDefault).
  dialog.open = true;
  assert.equal(key('/'), false);
});
