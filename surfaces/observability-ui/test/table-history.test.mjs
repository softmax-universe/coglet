import assert from 'node:assert/strict';
import test from 'node:test';
import { createTable } from '../table.mjs';
import { normalizeSnapshot as createModel } from '../model.mjs';

// Just the DOM used by the table; assertions inspect the drawn SVG paths.
class Element {
  constructor(tag) {
    this.tag = tag; this.children = []; this.dataset = {}; this.style = {};
    this.attrs = new Map(); this.className = ''; this.listeners = new Map();
    this.classList = {
      toggle: (name, on) => {
        const names = new Set(this.className.split(' ').filter(Boolean));
        if (on) names.add(name); else names.delete(name);
        this.className = [...names].join(' ');
      },
      add: name => this.classList.toggle(name, true),
    };
  }
  append(...items) { for (const item of items) { item.parent = this; this.children.push(item); } }
  replaceChildren(...items) { this.children = []; this.append(...items); }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this); }
  set textContent(text) { this.text = String(text); this.children = []; }
  get textContent() { return this.text ?? this.children.map(c => c.textContent).join(''); }
  setAttribute(key, value) { this.attrs.set(key, String(value)); if (key === 'class') this.className = value; }
  getAttribute(key) { return this.attrs.get(key); }
  removeAttribute(key) { this.attrs.delete(key); }
  addEventListener(key, fn) { this.listeners.set(key, fn); }
  removeEventListener() {}
  querySelectorAll(selector) {
    return this.children.flatMap(c => [
      ...(selector.startsWith('.') ? selector.slice(1).split('.').every(name => c.className.split(' ').includes(name)) : c.tag === selector) ? [c] : [],
      ...c.querySelectorAll(selector),
    ]);
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
}

const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};
const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
const at = 1_800_000_000_000, step = 180_000;
const history = steps => ({ step, count: 3, end: at + step, now: at + step, since: at - 2 * step, nodes: { a: { steps } } });

function fixture(t) {
  let now = 0;
  const globals = {
    document: { createElement: tag => new Element(tag), createElementNS: (_, tag) => new Element(tag), createTextNode: text => {
      const n = new Element('#text'); n.textContent = text; return n;
    } },
    localStorage: { getItem: () => null, setItem() {} },
    performance: { now: () => now },
  };
  for (const [key, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => { if (descriptor) Object.defineProperty(globalThis, key, descriptor); else delete globalThis[key]; });
  }
  const requests = [], root = new Element('main');
  const table = createTable(root, { onSelect() {}, loadTrends: window => {
    const request = { ...deferred(), window }; requests.push(request); return request.promise;
  } });
  t.after(() => table.destroy());
  const render = (n = 0, scope = false) => table.render(createModel({ scope: scope ? 'new' : 's', root: {
    id: 'a', label: 'a', kind: 'coglet', status: 'running',
    stats: { at: at + n * 5000, steps: n * 10, failed: 0, waiting: 0 },
  } }), scope);
  const bars = () => root.querySelector('.tp-body').querySelector('.tp-line.rate').dataset.d;
  const window = w => table.toolbar.querySelectorAll('button').find(b => b.dataset.window === w).listeners.get('click')();
  render(); table.show(true);
  const total = () => root.querySelector('.tp-sums').querySelector('.tp-line.rate').dataset.d;
  return { table, requests, render, bars, total, window, advance: ms => { now += ms; } };
}

test('a held history request can be retried, but cannot overwrite its newer answer', async t => {
  const f = fixture(t), [a] = f.requests;
  f.advance(59_999); f.render();
  assert.equal(f.requests.length, 1);
  f.advance(2); f.render();
  const b = f.requests[1];
  assert.equal(b.window, a.window);
  assert.equal(f.requests.length, 2, 'retry a held request after 60 seconds');
  b.resolve(history([1, 2, 4])); await flush();
  const newer = f.bars();
  assert.match(newer, /M0 /);
  a.resolve(history([4, 0, 0])); await flush();
  assert.equal(f.bars(), newer, 'late valid history must not redraw older bars');
  f.render();
  assert.equal(f.bars(), newer, 'late history must not enter the cache either');
});

test('a superseded rejection leaves the replacement held and retryable', async t => {
  const f = fixture(t), [a] = f.requests;
  f.advance(60_001); f.render();
  const b = f.requests[1];
  a.reject(Error('away')); await flush();
  f.advance(59_999); f.render();
  assert.equal(f.requests.length, 2, 'old rejection does not close the current request');
  f.advance(2); f.render();
  assert.equal(f.requests.length, 3, 'replacement remains retryable while held');
  f.requests[2].resolve(history([1, 2, 4])); await flush();
  const newer = f.bars();
  b.reject(Error('also away')); await flush();
  assert.equal(f.bars(), newer);
});

test('a superseded answer does not clear locally observed trends', async t => {
  const f = fixture(t), [a] = f.requests;
  f.advance(60_001); f.render(1);
  f.requests[1].resolve(null); await flush();
  f.render(2);
  const local = f.bars();
  assert.match(local, /M/);
  a.resolve(history([4, 0, 0])); await flush();
  f.window('5m'); // no host history here: use the locally observed counters
  const fiveMinutes = f.bars();
  assert.match(fiveMinutes, /M/);
  f.window('1h');
  assert.equal(f.bars(), local);
});

test('answers from a previous scope cannot replace the current scope history', async t => {
  const f = fixture(t), [a] = f.requests;
  f.render(0, true);
  assert.equal(f.requests.length, 2, 'new scope does not wait for old history');
  f.requests[1].resolve(history([1, 2, 4])); await flush();
  const current = f.bars();
  a.resolve(history([4, 0, 0])); await flush();
  f.render(1);
  assert.equal(f.bars(), current);
});

// The row's and the summary's line of one column: what the person sees of the history.
const shown = f => [f.bars(), f.total()];

test('a history answer that comes while paused is drawn only after resume', async t => {
  const f = fixture(t), [a] = f.requests;
  f.render(1);
  f.table.setPaused(true);
  const frozen = shown(f);
  a.resolve(history([1, 2, 4])); await flush();
  assert.deepEqual(shown(f), frozen);
  f.table.show(true); // a redraw while paused does not let it in either
  assert.deepEqual(shown(f), frozen);
  f.table.setPaused(false);
  for (const bars of shown(f)) assert.match(bars, /M0 /);
  assert.equal(f.requests.length, 1, 'the held answer is used, not asked for again');
});

test('a window chosen while paused gets its own history after resume', async t => {
  const f = fixture(t), [a] = f.requests;
  f.render(1);
  f.table.setPaused(true);
  a.resolve(history([1, 2, 4])); await flush();
  f.window('5m');
  const frozen = shown(f);
  f.requests[1].resolve(history([4, 2, 1])); await flush();
  assert.deepEqual(shown(f), frozen);
  f.table.setPaused(false);
  const five = shown(f);
  assert.notDeepEqual(five, frozen);
  f.window('1h');
  for (const bars of shown(f)) assert.match(bars, /M0 /);
  assert.notDeepEqual(shown(f), five);
  assert.equal(f.requests.length, 2);
});

test('a history held while paused does not outlive its scope', async t => {
  const f = fixture(t), [a] = f.requests;
  f.table.setPaused(true);
  a.resolve(history([1, 2, 4])); await flush();
  f.render(0, true);
  const fresh = shown(f);
  f.table.setPaused(false);
  assert.deepEqual(shown(f), fresh);
  assert.equal(f.requests.length, 2, 'the new scope asks on resume');
  f.requests[1].resolve(history([4, 2, 1])); await flush();
  assert.notDeepEqual(shown(f), fresh);
});

test('a superseded answer cannot replace the one held while paused', async t => {
  const f = fixture(t), [a] = f.requests;
  f.table.setPaused(true);
  f.advance(60_001); f.window('1h');
  f.requests[1].resolve(history([1, 2, 4])); await flush();
  a.resolve(history([4, 2, 1])); await flush();
  f.table.setPaused(false);
  const resumed = shown(f);
  f.window('1h'); // draws the cache again
  assert.deepEqual(shown(f), resumed);
  for (const bars of resumed) assert.match(bars, /M0 .*V0\.0H2\.8/, 'the replacement, highest in its last bar');
});

test('a history held too long while paused is dropped and asked for again', async t => {
  const f = fixture(t), [a] = f.requests;
  f.table.setPaused(true);
  const frozen = shown(f);
  a.resolve(history([1, 2, 4])); await flush();
  f.advance(180_001);
  f.table.setPaused(false);
  assert.deepEqual(shown(f), frozen);
  assert.equal(f.requests.length, 2);
});

test('showing the table again while paused keeps the lines that were shown', async t => {
  const f = fixture(t), [a] = f.requests;
  a.resolve(null); await flush();
  f.render(1);
  f.table.setPaused(true);
  const frozen = shown(f);
  f.advance(5_000); f.render(9);
  f.table.show(false); f.table.show(true);
  assert.deepEqual(shown(f), frozen);
  f.table.setPaused(false);
  assert.notDeepEqual(shown(f), frozen);
});
