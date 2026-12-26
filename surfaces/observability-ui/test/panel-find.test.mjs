import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';

// Find on the map matches what a node says of itself and reports, as the table's filter does.

// Just enough DOM for createPanel and its Find dialog.
class StubNode {
  constructor(tag) {
    this.localName = tag;
    this.children = [];
    this.attrs = new Map();
    this.listeners = new Map();
    this.className = '';
    this.style = {};
    this.dataset = {};
    this.value = '';
    this.text = '';
    this.classList = { toggle() {} };
  }
  setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'class') this.className = String(v); }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  removeAttribute(k) { this.attrs.delete(k); }
  set textContent(t) { this.children = []; this.text = String(t); }
  get textContent() { return this.text + this.children.map(c => c.textContent).join(''); }
  append(...items) { this.children.push(...items.map(i => (typeof i === 'string' ? { textContent: i } : i))); }
  replaceChildren(...items) { this.children = []; this.text = ''; this.append(...items); }
  addEventListener(type, fn) { this.listeners.set(type, fn); }
  dispatch(type) { this.listeners.get(type)?.({ type, target: this }); }
  querySelector(sel) {
    for (const c of this.children) {
      if (sel.startsWith('.') ? c.className?.split(' ').includes(sel.slice(1)) : c.localName === sel) return c;
      const found = c.querySelector?.(sel);
      if (found) return found;
    }
    return null;
  }
  showModal() { this.open = true; }
  focus() {}
}
globalThis.document = {
  createElement: tag => new StubNode(tag),
  createElementNS: (ns, tag) => new StubNode(tag),
};

const { createPanel } = await import('../panel.mjs');

const snapshot = {
  scope: 'test',
  root: {
    id: 'root', label: 'Root', kind: 'cogent', status: 'running',
    children: [
      { id: 'mill', label: 'Mill', status: 'faulted', note: 'disk quota exceeded' },
      { id: 'loom', label: 'Loom', status: 'paused', subtitle: 'waiting for a reviewer' },
      { id: 'kiln', label: 'Kiln', status: 'idle', stats: { pid: 48213, owner: 'ada' } },
      { id: 'bare', label: 'Bare', status: 'idle', stats: {} },
    ],
  },
  edges: [],
};

function find() {
  const root = new StubNode('div');
  root.id = 'root';
  const panel = createPanel(root, {});
  panel.openSearch(normalizeSnapshot(snapshot));
  const dialog = root.querySelector('dialog');
  const input = dialog.querySelector('input');
  const results = dialog.querySelector('.obs-search-results');
  return (query) => {
    input.value = query;
    input.dispatch('input');
    return results.children.map(row => row.children[0].textContent);
  };
}

test('Find matches the status', () => {
  const search = find();
  assert.deepEqual(search('faulted'), ['Mill']);
  assert.deepEqual(search('Paused'), ['Loom']);
});

test('Find matches a fault reason that is only in the note', () => {
  assert.deepEqual(find()('quota'), ['Mill']);
});

test('Find matches the subtitle', () => {
  assert.deepEqual(find()('reviewer'), ['Loom']);
});

test('Find matches the reported process number and owner', () => {
  const search = find();
  assert.deepEqual(search('48213'), ['Kiln']);
  assert.deepEqual(search('ada'), ['Kiln']);
});

test('what a node does not report is not searched as text', () => {
  const search = find();
  assert.deepEqual(search('null'), []);
  assert.deepEqual(search('undefined'), []);
});
