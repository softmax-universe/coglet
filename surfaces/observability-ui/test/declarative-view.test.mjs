import assert from 'node:assert/strict';
import test, { before } from 'node:test';

// ---- Minimal DOM stub (just what panel.mjs renderDescriptors touches) ----
class StubNode {
  constructor(tag, ns) {
    this.tagName = tag; this.namespaceURI = ns; this.children = []; this.parent = null;
    this.attrs = {}; this.listeners = {}; this._text = ''; this.className = ''; this.hidden = false;
    this.disabled = false; this.dataset = {}; this.style = {};
  }
  setAttribute(k, v) { this.attrs[k] = String(v); if (k.startsWith('data-')) this.dataset[k.slice(5)] = String(v); if (k === 'hidden') this.hidden = true; }
  getAttribute(k) { return this.attrs[k]; }
  set textContent(v) { this.children = []; this._text = String(v); }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...items) { for (const i of items) { const n = typeof i === 'string' ? Object.assign(new StubNode('#text'), { _text: i }) : i; n.parent = this; this.children.push(n); } }
  appendChild(n) { this.append(n); return n; }
  replaceChildren(...items) { this.children = []; this.append(...items); }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this); this.parent = null; }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  async click(init = {}) { for (const fn of this.listeners.click || []) await fn({ shiftKey: false, metaKey: false, ctrlKey: false, ...init }); }
  walk(out = []) { out.push(this); for (const c of this.children) c.walk(out); return out; }
  find(tag) { return this.walk().filter(n => n.tagName === tag); }
}
globalThis.document = {
  createElement: tag => new StubNode(tag),
  createElementNS: (ns, tag) => new StubNode(tag, ns),
  createTextNode: t => Object.assign(new StubNode('#text'), { _text: t }),
};

let viewDescriptors, renderDescriptors;
before(async () => {
  ({ viewDescriptors, renderDescriptors } = await import('../panel.mjs'));
});

const node = { address: 'a.b', cogletType: 'T' };
const tick = () => new Promise(r => setImmediate(r));

// ---- viewDescriptors ----
test('viewDescriptors ignores missing/unknown/malformed producers', () => {
  assert.deepEqual(viewDescriptors({}, node, 's'), []);
  assert.deepEqual(viewDescriptors({ cogletViews: {} }, node, 's'), []);
  assert.deepEqual(viewDescriptors({ cogletViews: { Other: { s: [{ type: 'kv' }] } } }, node, 's'), []);
  assert.deepEqual(viewDescriptors({ cogletViews: { T: { s: 'nope' } } }, node, 's'), []);
  assert.deepEqual(viewDescriptors({ cogletViews: { T: { s: () => ({}) } } }, node, 's'), []);
  assert.deepEqual(viewDescriptors({ cogletViews: { T: { s: () => { throw new Error('x'); } } } }, node, 's'), []);
  // inherited keys (e.g. toString / __proto__) are not treated as views
  assert.deepEqual(viewDescriptors({ cogletViews: {} }, { cogletType: 'toString' }, 's'), []);
});

test('viewDescriptors accepts arrays and producer functions receiving the node', () => {
  const list = [{ type: 'pills', items: ['x'] }];
  assert.equal(viewDescriptors({ cogletViews: { T: { s: list } } }, node, 's'), list);
  let seen;
  assert.equal(viewDescriptors({ cogletViews: { T: { s: n => (seen = n, list) } } }, node, 's'), list);
  assert.equal(seen, node);
});

// ---- renderDescriptors ----
test('renderDescriptors skips unknown, null, and non-plain descriptors', () => {
  class Fancy { constructor() { this.type = 'kv'; } }
  const wrap = renderDescriptors([
    null, undefined, 'kv', 5, [], { type: 'script' }, { type: 'html', html: '<b>' },
    new Fancy(), Object.create(null, { type: { value: 'kv' } }), { type: 'kv', items: [['k', 'v']] },
  ], node);
  const sections = wrap.find('section');
  assert.equal(sections.length, 1);
  assert.equal(sections[0].dataset['view-type'], 'kv');
});

test('renderDescriptors renders scalar-only text and drops objects/functions', () => {
  const evil = { toString() { return 'PWNED'; } };
  const wrap = renderDescriptors([
    { type: 'kv', title: evil, items: [['a', 1], ['b', true], ['c', evil], ['d', () => 'x'], 'notpair', ['e', null]] },
    { type: 'pills', items: ['p', 2, evil, undefined, false] },
    { type: 'table', columns: ['c1', evil], rows: [[1, 'two', evil], 'bad', ['x']] },
  ], node);
  const text = wrap.textContent;
  assert.ok(!text.includes('PWNED'));
  assert.ok(!text.includes('=>'));
  assert.deepEqual(wrap.find('dt').map(n => n.textContent), ['a', 'b', 'c', 'd', 'e']);
  assert.deepEqual(wrap.find('dd').map(n => n.textContent), ['1', 'true', '', '', '']);
  assert.deepEqual(wrap.find('span').map(n => n.textContent), ['p', '2', '', '', 'false']);
  assert.equal(wrap.find('h3').length, 0, 'non-scalar title yields no heading');
  assert.deepEqual(wrap.find('th').map(n => n.textContent), ['c1', '']);
  assert.deepEqual(wrap.find('tr').slice(1).map(tr => tr.find('td').map(td => td.textContent)), [['1', 'two', ''], ['x']]);
});

test('renderDescriptors tolerates non-array collections', () => {
  const wrap = renderDescriptors([
    { type: 'kv', items: 'x' }, { type: 'pills', items: {} }, { type: 'table', columns: 1, rows: 'r' }, { type: 'sparkline', values: 'z' },
  ], node);
  assert.equal(wrap.find('section').length, 4);
  assert.equal(wrap.find('dt').length + wrap.find('td').length + wrap.find('path').length, 0);
});

test('metrics show value, unit, limit, level, trend and note, and only what is there', () => {
  const evil = { toString() { return 'PWNED'; } };
  const wrap = renderDescriptors([{ type: 'metrics', title: 'Jobs', source: 'From the coglet', items: [
    { name: 'open', label: 'Open', value: 150, unit: 'jobs', max: 100, level: 'warn', trend: [1, 2, null, 3], note: 'filling up' },
    { name: 'ratio', value: 0.123456, level: 'constructor', trend: [1], max: 0 },
    { name: 'phase', value: 'reading' }, { name: 'big', value: 1234567 }, { name: 'mem', value: 2097152, unit: 'B' },
    { name: evil, value: evil, unit: 'B', level: { toString: 1, valueOf: 1 }, max: evil, trend: evil, note: evil }, null, 'x',
    { name: 'long', value: 1, trend: Array(300_000).fill(1) },
  ] }], node);
  const by = cls => wrap.walk().filter(n => (n.attrs.class ?? n.className) === cls);
  assert.deepEqual(by('cv-value').map(n => n.textContent),
    ['150 of 100 jobs', '0.1235', 'reading', '1,234,567', '2.0 MiB', '—', '1']);
  assert.deepEqual(by('cv-metric').map(n => n.dataset.level), ['warn', 'ok', 'ok', 'ok', 'ok', 'ok', 'ok']);
  assert.deepEqual(by('cv-level').map(n => n.textContent), ['warning']);
  assert.deepEqual(by('cv-bar').map(n => n.children[0].style.width), ['100%']);
  assert.equal(wrap.find('path').length, 2);
  assert.deepEqual(by('cv-note').map(n => n.textContent), ['filling up']);
  assert.deepEqual(by('cv-source').map(n => n.textContent), ['From the coglet']);
  assert.ok(!wrap.textContent.includes('PWNED'));
});

test('sparkline color is validated and never injected as arbitrary attribute text', () => {
  const stroke = color => renderDescriptors([{ type: 'sparkline', values: [1, 2, 3], color }], node).find('path')[0].attrs.stroke;
  assert.equal(stroke('#ff0000'), '#ff0000');
  const fallback = stroke(undefined);
  assert.match(fallback, /^#[0-9a-f]{3,8}$/i);
  for (const bad of ['red', 'url(javascript:alert(1))', '#zzz', '#ff0000;fill:red', '" onload="x', { a: 1 }, 7]) {
    assert.equal(stroke(bad), fallback, `rejects ${JSON.stringify(bad)}`);
  }
});

test('sparkline drops non-finite values and needs >= 2 finite points for a path', () => {
  const paths = values => renderDescriptors([{ type: 'sparkline', values }], node).find('path');
  assert.equal(paths([1, NaN, Infinity, '3', null]).length, 0);
  assert.equal(paths([1, 2]).length, 1);
  const d = paths([1, NaN, 3])[0].attrs.d;
  assert.equal((d.match(/M/g) || []).length, 2, 'gap splits the path');
});

test('action buttons are disabled without a handler or string id', () => {
  const btn = (d, options) => renderDescriptors([{ type: 'action', ...d }], node, options).find('button')[0];
  assert.equal(btn({ id: 'go' }, {}).disabled, true);
  assert.equal(btn({ id: 5 }, { onViewAction() {} }).disabled, true);
  assert.equal(btn({}, { onViewAction() {} }).disabled, true);
  assert.equal(btn({ id: 'go', label: 'Go' }, { onViewAction() {} }).disabled, false);
  assert.equal(btn({ id: 'go' }, { onViewAction() {} }).textContent, 'Action');
  assert.equal(btn({ id: 'go', label: {} }, { onViewAction() {} }).textContent, 'Action');
});

test('action click dispatches symbolically (address, id) only and ignores descriptor callbacks/urls', async () => {
  const calls = [];
  const options = { onViewAction: async (...a) => { calls.push(a); } };
  let ran = false;
  const wrap = renderDescriptors([{ type: 'action', id: 'restart', label: 'R', onClick() { ran = true; }, href: 'javascript:alert(1)', run: () => { ran = true; } }], node, options);
  const [button] = wrap.find('button');
  await button.click();
  assert.deepEqual(calls, [['a.b', 'restart']]);
  assert.equal(ran, false);
  assert.equal(wrap.find('span')[0].textContent, 'Action completed');
  assert.equal(button.disabled, false, 'button re-enabled after completion');
});

test('action failure reports status and re-enables', async () => {
  const options = { onViewAction: async () => { throw new Error('boom'); } };
  const wrap = renderDescriptors([{ type: 'action', id: 'x' }], node, options);
  const [button] = wrap.find('button');
  await button.click();
  assert.equal(wrap.find('span')[0].textContent, 'Action failed');
  assert.equal(button.disabled, false);
});

test('pending dispatch is deduped per options+node+id, including across re-rendered buttons', async () => {
  let release, count = 0;
  const gate = new Promise(r => { release = r; });
  const options = { onViewAction: async () => { count++; await gate; } };
  const desc = [{ type: 'action', id: 'slow' }];
  const first = renderDescriptors(desc, node, options).find('button')[0];
  const p1 = first.click();
  await tick();
  assert.equal(first.disabled, true);
  await first.click(); // double click while pending
  // A re-render while pending yields a disabled button that cannot dispatch
  const second = renderDescriptors(desc, node, options).find('button')[0];
  assert.equal(second.disabled, true);
  await second.click();
  assert.equal(count, 1);
  // A different action id / node / options instance is independent
  const other = renderDescriptors([{ type: 'action', id: 'other' }], node, options).find('button')[0];
  assert.equal(other.disabled, false);
  const otherNode = renderDescriptors(desc, { address: 'z' }, options).find('button')[0];
  assert.equal(otherNode.disabled, false);
  const otherOpts = renderDescriptors(desc, node, { onViewAction: async () => {} }).find('button')[0];
  assert.equal(otherOpts.disabled, false);
  release(); await p1; await tick();
  assert.equal(first.disabled, false);
  assert.equal(second.disabled, false, 'late-rendered button re-enabled too');
  await first.click();
  assert.equal(count, 2, 'dispatch allowed again after completion');
});
