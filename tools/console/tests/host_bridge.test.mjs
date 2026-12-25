// Run from the repo root: node --test tools/console/tests/*.test.mjs
//
// Pins the page half of the Softmax.app Console bridge: the inline `hostMJS` Swift
// multi-line string in apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift, which is
// served as host.mjs. The Swift XCTests only cover the native half, so this test extracts
// the literal at test time (no copy to drift), dedents it, and runs it unmodified under a
// DOM / window.webkit stub with a stub `index.mjs` that records createObservabilityUI.
// Test-only: no production file is changed. If the Swift literal changes shape the
// extraction fails loudly instead of silently testing something else.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync, mkdtempSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';

const SWIFT = fileURLToPath(new URL('../../../apps/softmax-mac/Sources/SoftmaxApp/ConsoleWindow.swift', import.meta.url));

function extractHostMJS() {
  const src = readFileSync(SWIFT, 'utf8');
  const m = /hostMJS = """\n([\s\S]*?)\n    """/.exec(src);
  assert.ok(m, 'ConsoleWindow.swift: could not find the `hostMJS = """` multi-line literal (shape changed?)');
  const lines = m[1].split('\n');
  for (const line of lines) {
    assert.ok(line === '' || line.startsWith('    '), `hostMJS line is not indented by 4 spaces: ${JSON.stringify(line)}`);
  }
  const js = lines.map(l => l.slice(4)).join('\n');
  assert.ok(js.trim().length > 0, 'extracted hostMJS is empty');
  // A Swift interpolation would make the literal not valid JS verbatim.
  assert.ok(!js.includes('\\('), 'hostMJS contains a Swift interpolation `\\(`; extraction is no longer faithful');
  assert.ok(js.includes("from './index.mjs'"), 'hostMJS no longer imports ./index.mjs');
  return js;
}

const HOST_JS = extractHostMJS();
const ROOT_DIR = mkdtempSync(join(tmpdir(), 'host-bridge-'));

// The stub index.mjs reads its recorder from globalThis, set per case before the import.
const STUB_INDEX = `
export function createObservabilityUI(root, options) {
  return globalThis.__hostBridgeStub.create(root, options);
}
`;

function stubElement(id) {
  const listeners = {};
  const el = {
    id, hidden: false, value: '', files: undefined, clicks: 0, listeners,
    addEventListener(type, fn) { (listeners[type] ??= []).push(fn); },
    click() { el.clicks++; },
    querySelector: () => null,
  };
  return el;
}

// What the native side says with each push: it can carry out every action.
const ALL = {onSendEvent: true, onJoinSession: true, onQueryMemories: true};
const push = (snapshot, grants = ALL) => globalThis.window.__softmaxConsoleUpdate(snapshot, grants);

const tick = async (n = 6) => { for (let i = 0; i < n; i++) await new Promise(r => setImmediate(r)); };

let caseNo = 0;
// Boots a fresh host.mjs instance. `inspect` / `operator` are handler objects or null.
async function boot({inspect = null, operator = null, cohort = null} = {}) {
  const els = Object.fromEntries(['app', 'host-controls', 'import-btn', 'live-btn', 'import-file', 'signin-btn'].map(id => [id, stubElement(id)]));
  const updates = [];
  const rec = {
    options: undefined, root: undefined, updates, destroyed: 0, cleared: 0,
    create(root, options) {
      rec.root = root; rec.options = options;
      return {update: v => updates.push(v), clearSelection: () => { rec.cleared++; }, destroy: () => { rec.destroyed++; }};
    },
  };
  const handlers = {};
  if (inspect) handlers.softmaxInspect = inspect;
  if (operator) handlers.softmaxOperator = operator;
  if (cohort) handlers.softmaxCohort = cohort;
  const win = {};
  if (inspect || operator || cohort) win.webkit = {messageHandlers: handlers};
  const defineGlobal = (k, v) => Object.defineProperty(globalThis, k, {value: v, configurable: true, writable: true});
  defineGlobal('window', win);
  defineGlobal('document', {getElementById: id => els[id] ?? null});
  defineGlobal('__hostBridgeStub', rec);
  // Distinct directory per case so ./index.mjs and host.mjs are fresh module instances.
  const dir = join(ROOT_DIR, `case-${++caseNo}`);
  const {mkdirSync} = await import('node:fs');
  mkdirSync(dir);
  writeFileSync(join(dir, 'index.mjs'), STUB_INDEX);
  writeFileSync(join(dir, 'host.mjs'), HOST_JS);
  await import(pathToFileURL(join(dir, 'host.mjs')).href);
  return {els, rec, win, updates, options: rec.options};
}

const fileOf = (text, size = text.length) => ({size, text: async () => text});
// Fire the file input's change listener with a (possibly absent) selected file.
async function chooseFile(h, file) {
  const input = h.els['import-file'];
  input.files = file ? [file] : [];
  input.value = 'C:\\fakepath\\x.json';
  for (const fn of input.listeners.change) await fn({});
  await tick();
}
const spyHandler = (impl = async () => 'ok') => {
  const calls = [];
  return {calls, postMessage: async msg => { calls.push(msg); return impl(msg); }};
};

// ---- (1) no handlers --------------------------------------------------------
test('without webkit handlers options carry only brand, allowFreeformEvents, overview and the toolbar', async () => {
  const h = await boot();
  assert.deepEqual(h.options, {brand: 'Softmax', allowFreeformEvents: false, overview: true, toolbar: h.els['host-controls']});
  assert.equal('onSendEvent' in h.options, false);
  assert.equal('onJoinSession' in h.options, false);
  assert.equal('onQueryMemories' in h.options, false);
  assert.equal(h.rec.root, h.els.app, 'UI mounted on #app');
});

test('window.webkit present but with no known handler also yields no callbacks', async () => {
  const h = await boot({});
  assert.deepEqual(Object.keys(h.options).sort(), ['allowFreeformEvents', 'brand', 'overview', 'toolbar']);
});

// ---- (2) operator bridge ----------------------------------------------------
test('softmaxOperator: onSendEvent / onJoinSession post the expected messages and resolve on exactly "ok"', async () => {
  const operator = spyHandler();
  const h = await boot({operator});
  push({scope: 's'});
  assert.equal(typeof h.options.onSendEvent, 'function');
  assert.equal(typeof h.options.onJoinSession, 'function');
  assert.equal('onQueryMemories' in h.options, false, 'no inspect handler => no memory query');
  assert.equal(await h.options.onSendEvent('hub.router', 'ping', {a: 1}), undefined);
  assert.equal(await h.options.onJoinSession('hub.router', 'sess-1'), undefined);
  assert.deepEqual(operator.calls, [
    {kind: 'sendEvent', address: 'hub.router', eventType: 'ping', payload: {a: 1}},
    {kind: 'joinSession', address: 'hub.router', sessionId: 'sess-1'},
  ]);
});

test('softmaxOperator: any non-"ok" reply or thrown error rejects with a generic error', async () => {
  for (const reply of ['OK', 'ok ', 'denied', '', undefined, null, true, 1, {ok: true}]) {
    const h = await boot({operator: spyHandler(async () => reply)});
    push({scope: 's'});
    await assert.rejects(() => h.options.onSendEvent('a', 't', {}), e => e instanceof Error && e.message === 'operator request failed',
      `reply ${JSON.stringify(reply)} must reject`);
    await assert.rejects(() => h.options.onJoinSession('a', 's'), {message: 'operator request failed'});
  }
  const h = await boot({operator: spyHandler(async () => { throw new Error('secret native detail'); })});
  push({scope: 's'});
  for (const call of [() => h.options.onSendEvent('a', 't', {}), () => h.options.onJoinSession('a', 's')]) {
    await assert.rejects(call, e => e.message === 'operator request failed' && !/secret/.test(e.message));
  }
  const sync = await boot({operator: {postMessage() { throw new Error('sync native detail'); }}});
  push({scope: 's'});
  await assert.rejects(() => sync.options.onSendEvent('a', 't', {}), {message: 'operator request failed'});
});

// ---- (3) inspect bridge + live fencing --------------------------------------
test('softmaxInspect: __softmaxConsoleUpdate forwards to ui.update and onQueryMemories posts the live scope', async () => {
  const result = [{id: 1}];
  const inspect = spyHandler(async () => result);
  const h = await boot({inspect});
  assert.equal(typeof window.__softmaxConsoleUpdate, 'function');
  const snap = {scope: 'gen-1', nodes: []};
  push(snap);
  assert.equal(typeof h.options.onQueryMemories, 'function');
  assert.deepEqual(h.updates, [snap]);
  assert.equal(h.updates[0], snap);
  assert.equal('onSendEvent' in h.options, false, 'no operator handler => no operator callbacks');
  assert.equal(await h.options.onQueryMemories('hub.memory', 'foo'), result);
  await h.options.onQueryMemories('hub.memory', undefined);
  await h.options.onQueryMemories('hub.memory', null);
  await h.options.onQueryMemories('hub.memory', 42);
  assert.deepEqual(inspect.calls, [
    {kind: 'queryMemories', address: 'hub.memory', query: 'foo', scope: 'gen-1'},
    {kind: 'queryMemories', address: 'hub.memory', query: '', scope: 'gen-1'},
    {kind: 'queryMemories', address: 'hub.memory', query: '', scope: 'gen-1'},
    {kind: 'queryMemories', address: 'hub.memory', query: '42', scope: 'gen-1'},
  ]);
  // The scope follows the most recent live snapshot, never a stale one.
  push({scope: 'gen-2'});
  await h.options.onQueryMemories('hub.memory', 'x');
  assert.equal(inspect.calls.at(-1).scope, 'gen-2');
});

test('onQueryMemories rejects without posting before any update or when scope is not a string', async () => {
  const inspect = spyHandler();
  const h = await boot({inspect});
  push(null);
  await assert.rejects(() => h.options.onQueryMemories('a', 'q'), {message: 'memory query failed'});
  for (const bad of [{}, {scope: 5}, {scope: null}, {scope: ['x']}, null]) {
    push(bad);
    await assert.rejects(() => h.options.onQueryMemories('a', 'q'), {message: 'memory query failed'});
  }
  assert.equal(inspect.calls.length, 0, 'postMessage never called');
  // An empty-string scope is still a string and is forwarded as-is (pins current behaviour).
  push({scope: ''});
  await h.options.onQueryMemories('a', 'q');
  assert.equal(inspect.calls.length, 1);
  assert.equal(inspect.calls[0].scope, '');
});

test('a native inspect rejection or sync throw is mapped to the generic error', async () => {
  for (const postMessage of [async () => { throw new Error('native secret'); }, () => { throw new Error('sync secret'); }]) {
    const h = await boot({inspect: {postMessage}});
    push({scope: 's'});
    await assert.rejects(() => h.options.onQueryMemories('a', 'q'), e => e.message === 'memory query failed');
  }
});

// ---- (4) import / live fencing ----------------------------------------------
test('clicking Import JSON clicks the hidden file input', async () => {
  const h = await boot();
  h.els['import-btn'].listeners.click[0]();
  assert.equal(h.els['import-file'].clicks, 1);
});

test('valid imported JSON enters imported mode: live frames are buffered and memory queries are refused', async () => {
  const inspect = spyHandler(async () => ['m']);
  const h = await boot({inspect});
  const live1 = {scope: 'live-1'};
  push(live1);
  assert.deepEqual(h.updates, [live1]);
  h.els['live-btn'].hidden = true; // as in index.html: hidden until an import happens
  const query = h.options.onQueryMemories;
  const imported = {scope: 'attacker-scope', nodes: [1]};
  await chooseFile(h, fileOf(JSON.stringify(imported)));
  assert.equal(h.els['import-file'].value, '', 'file input reset so the same file can be re-imported');
  assert.equal(h.els['live-btn'].hidden, false);
  assert.deepEqual(h.updates.at(-1), imported);
  assert.equal(h.updates.length, 2);
  // Live frames while imported: remembered but not shown.
  const live2 = {scope: 'live-2'};
  push(live2);
  assert.equal(h.updates.length, 2, 'ui.update not called for live frame while imported');
  // Memory queries must not run, even though a live scope exists (and never use imported scope).
  assert.equal('onQueryMemories' in h.options, false, 'a file offers no query');
  await assert.rejects(() => query('a', 'q'), {message: 'memory query failed'});
  assert.equal(inspect.calls.length, 0);
  // Back to live: re-applies the newest buffered live frame and re-enables queries.
  h.els['live-btn'].listeners.click[0]();
  assert.equal(h.els['live-btn'].hidden, true);
  assert.equal(h.updates.length, 3);
  assert.equal(h.updates.at(-1), live2);
  assert.deepEqual(await h.options.onQueryMemories('a', 'q'), ['m']);
  assert.deepEqual(inspect.calls, [{kind: 'queryMemories', address: 'a', query: 'q', scope: 'live-2'}]);
  // And live frames flow again.
  const live3 = {scope: 'live-3'};
  push(live3);
  assert.equal(h.updates.at(-1), live3);
});

test('Live Softmax with no live snapshot yet only hides the button and does not call ui.update', async () => {
  const h = await boot({inspect: spyHandler()});
  await chooseFile(h, fileOf('{"a":1}'));
  assert.equal(h.updates.length, 1);
  h.els['live-btn'].listeners.click[0]();
  assert.equal(h.els['live-btn'].hidden, true);
  assert.equal(h.updates.length, 1);
  assert.equal('onQueryMemories' in h.options, false, 'nothing live yet => nothing to query');
});

test('invalid JSON imports as ui.update(null) in imported mode with the live button visible', async () => {
  const h = await boot({inspect: spyHandler()});
  h.els['live-btn'].hidden = true;
  push({scope: 'live-1'});
  const query = h.options.onQueryMemories;
  await chooseFile(h, fileOf('{not json'));
  assert.equal(h.updates.length, 2);
  assert.equal(h.updates.at(-1), null);
  assert.equal(h.els['live-btn'].hidden, false);
  assert.equal(h.els['import-file'].value, '');
  push({scope: 'live-2'});
  assert.equal(h.updates.length, 2, 'still imported mode after a failed parse');
  assert.equal('onQueryMemories' in h.options, false);
  await assert.rejects(() => query('a', 'q'), {message: 'memory query failed'});
});

test('a file whose text() rejects is treated like a parse error', async () => {
  const h = await boot();
  h.els['live-btn'].hidden = true;
  await chooseFile(h, {size: 10, text: async () => { throw new Error('read failed'); }});
  assert.equal(h.updates.at(-1), null);
  assert.equal(h.els['live-btn'].hidden, false);
});

test('2 MiB cap: an oversized file is never read and imports as ui.update(null)', async () => {
  const h = await boot({inspect: spyHandler()});
  h.els['live-btn'].hidden = true;
  let read = 0;
  const big = {size: 2 * 1024 * 1024 + 1, text: async () => { read++; return '{}'; }};
  await chooseFile(h, big);
  assert.equal(read, 0, 'oversized file content is not read');
  assert.equal(h.updates.at(-1), null);
  assert.equal(h.els['live-btn'].hidden, false);
  // Pins current behaviour: the input value is reset before the size check, so the >2 MiB
  // path resets it too (the reset is the first thing after reading `files[0]`).
  assert.equal(h.els['import-file'].value, '');
  push({scope: 'x'});
  assert.equal(h.updates.length, 1, 'imported mode entered');
});

test('2 MiB cap is inclusive: exactly 2 MiB is still read and parsed', async () => {
  const h = await boot();
  await chooseFile(h, fileOf('{"ok":true}', 2 * 1024 * 1024));
  assert.deepEqual(h.updates.at(-1), {ok: true});
});

test('valid JSON null / non-object payloads are passed through to ui.update unchanged', async () => {
  const h = await boot();
  await chooseFile(h, fileOf('null'));
  assert.equal(h.updates.at(-1), null);
  await chooseFile(h, fileOf('[1,2]'));
  assert.deepEqual(h.updates.at(-1), [1, 2]);
  assert.equal(h.updates.length, 2);
});

test('a change event with no file is a no-op that leaves live mode intact', async () => {
  const h = await boot({inspect: spyHandler(async () => []) });
  h.els['live-btn'].hidden = true;
  await chooseFile(h, null);
  assert.equal(h.els['import-file'].value, '', 'value is still reset');
  assert.equal(h.updates.length, 0);
  assert.equal(h.els['live-btn'].hidden, true);
  const snap = {scope: 'live'};
  push(snap);
  assert.deepEqual(h.updates, [snap], 'not in imported mode');
  assert.equal(typeof h.options.onQueryMemories, 'function');
  await h.options.onQueryMemories('a', 'q');
});

test('a change event with files undefined is also a no-op', async () => {
  const h = await boot();
  const input = h.els['import-file'];
  input.files = undefined;
  for (const fn of input.listeners.change) await fn({});
  assert.equal(h.updates.length, 0);
  push({scope: 'l'});
  assert.equal(h.updates.length, 1);
});

// ---- cohort -----------------------------------------------------------------
test('says it is ready only once a snapshot can be taken', async () => {
  let taken;
  const cohort = spyHandler(async () => { taken = typeof globalThis.window.__softmaxConsoleUpdate; return 'ok'; });
  await boot({cohort});
  assert.deepEqual(cohort.calls, [{kind: 'ready'}]);
  assert.equal(taken, 'function');
});

test('the sign-in button shows only for a live snapshot that asks for it, and posts signIn', async () => {
  const cohort = spyHandler();
  const h = await boot({cohort});
  const button = h.els['signin-btn'];
  push({scope: 's', cloudSignIn: true});
  assert.equal(button.hidden, false);
  for (const fn of button.listeners.click) fn({});
  assert.deepEqual(cohort.calls.at(-1), {kind: 'signIn'});
  await chooseFile(h, fileOf('{"scope":"imported","cloudSignIn":true}'));
  assert.equal(button.hidden, true, 'an imported file never asks for a sign-in');
  push({scope: 's', cloudSignIn: true});
  assert.equal(button.hidden, true);
  for (const fn of h.els['live-btn'].listeners.click) fn({});
  assert.equal(button.hidden, false);
  push({scope: 's', cloudSignIn: false});
  assert.equal(button.hidden, true);
});

// ---- offered actions --------------------------------------------------------
const offered = h => ['onSendEvent', 'onJoinSession', 'onQueryMemories'].filter(name => name in h.options);
const everyHandler = () => ({operator: spyHandler(), inspect: spyHandler(async () => [])});

test('an action is offered only while the native side says it can carry it out', async () => {
  const h = await boot(everyHandler());
  const options = h.options;
  assert.deepEqual(offered(h), [], 'nothing before the first push');
  push({scope: 's'}, {onSendEvent: false, onJoinSession: false, onQueryMemories: false});
  assert.deepEqual(offered(h), []);
  for (const name of Object.keys(ALL)) {
    push({scope: 's'}, {[name]: true});
    assert.deepEqual(offered(h), [name]);
  }
  push({scope: 's'});
  assert.deepEqual(offered(h), ['onSendEvent', 'onJoinSession', 'onQueryMemories']);
  assert.equal(h.options, options, 'the panel keeps reading the same object');
  const cleared = h.rec.cleared;
  push({scope: 's'});
  assert.equal(h.rec.cleared, cleared, 'the same grants again leave the selection alone');
  push({scope: 's'}, {});
  assert.equal(h.rec.cleared, cleared + 1);
  for (const grants of [undefined, null, {}, {onSendEvent: 'true'}]) {
    window.__softmaxConsoleUpdate({scope: 's'}, grants);
    assert.deepEqual(offered(h), [], JSON.stringify(grants));
  }
});

test('a shown file offers no action, and Live Softmax brings back what the last push granted', async () => {
  for (const file of [fileOf('{"scope":"s"}'), fileOf('{not json'), {size: 2 * 1024 * 1024 + 1, text: async () => '{}'}]) {
    const h = await boot(everyHandler());
    push({scope: 's'});
    await chooseFile(h, file);
    assert.deepEqual(offered(h), []);
    push({scope: 's'}, {onJoinSession: true});
    assert.deepEqual(offered(h), [], 'a push while a file is shown offers nothing');
    h.els['live-btn'].listeners.click[0]();
    assert.deepEqual(offered(h), ['onJoinSession']);
  }
});

test('the pause button is hidden while a file is shown, and the file says what is wrong with it', async () => {
  const h = await boot();
  let pressed = 'true', banner = null;
  const pause = {
    hidden: false, getAttribute: () => pressed,
    click: () => { pressed = pressed === 'true' ? 'false' : 'true'; },
  };
  h.els.app.querySelector = selector => (selector === '.obs-error-banner' ? banner : pause);
  const load = async file => { banner = {textContent: 'Invalid snapshot: Snapshot must be an object'}; await chooseFile(h, file); };

  pause.click(); // paused
  await load(fileOf('{"scope":"s"}'));
  assert.equal(pause.hidden, true);
  assert.equal(pressed, 'true', 'resumed, so that the page takes the file');
  await load(fileOf('{not json'));
  assert.equal(banner.textContent, 'The file is not JSON');
  await load({size: 2 * 1024 * 1024 + 1, text: async () => '{}'});
  assert.equal(banner.textContent, 'The file is over 2 MiB');
  await load({size: 1, text: async () => { throw new Error('private detail'); }});
  assert.equal(banner.textContent, 'The file could not be read');
  assert.equal(pause.hidden, true);
  h.els['live-btn'].listeners.click[0]();
  assert.equal(pause.hidden, true, 'no live snapshot yet: the file is still on the page');
  push({scope: 's'});
  assert.equal(pause.hidden, false);
});
