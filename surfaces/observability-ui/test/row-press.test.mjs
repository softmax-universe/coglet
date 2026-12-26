// A press with Shift on a table row selects rows, not the page's text.
import assert from 'node:assert/strict';
import test from 'node:test';

// A DOM stub with what the page needs to draw the table and to take a press.
class StubNode {
  constructor() { this.parentNode = null; this.childNodes = []; }
  get children() { return this.childNodes.filter(c => c instanceof StubElement); }
  get childElementCount() { return this.children.length; }
  append(...items) {
    for (const item of items) {
      const node = typeof item === 'string' ? new StubText(item) : item;
      node.remove();
      node.parentNode = this;
      this.childNodes.push(node);
    }
  }
  appendChild(node) { this.append(node); return node; }
  replaceChildren(...items) {
    for (const c of this.childNodes) c.parentNode = null;
    this.childNodes = [];
    this.append(...items);
  }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.childNodes = this.parentNode.childNodes.filter(c => c !== this);
    this.parentNode = null;
  }
}

class StubText extends StubNode {
  constructor(text) { super(); this.textContent = String(text); }
}

class StubElement extends StubNode {
  constructor(tag) {
    super();
    this.localName = tag;
    this.tagName = tag.toUpperCase();
    this.attrs = new Map();
    this.listeners = new Map();
    this.style = {};
    this.dataset = {};
    this.className = '';
    this.hidden = false;
    this.classList = {
      contains: name => this.className.split(' ').includes(name),
      toggle: (name, on = !this.classList.contains(name)) => {
        const names = new Set(this.className.split(' ').filter(Boolean));
        if (on) names.add(name); else names.delete(name);
        this.className = [...names].join(' ');
        return on;
      },
      add: (...names) => names.forEach(n => this.classList.toggle(n, true)),
      remove: (...names) => names.forEach(n => this.classList.toggle(n, false)),
    };
  }
  get textContent() { return this.childNodes.map(c => c.textContent).join(''); }
  set textContent(v) { this.replaceChildren(String(v)); }
  setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'class') this.className = String(v); }
  removeAttribute(k) { this.attrs.delete(k); }
  getAttribute(k) { return this.attrs.get(k) ?? null; }
  getBoundingClientRect() { return { left: 0, top: 0, right: 1200, bottom: 800, width: 1200, height: 800 }; }
  addEventListener(type, fn) { this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]); }
  removeEventListener() {}
  focus() {}
  closest(sel) {
    for (let n = this; n instanceof StubElement; n = n.parentNode) if (n._matches(sel)) return n;
    return null;
  }
  _matches(sel) { return sel.startsWith('.') ? this.classList.contains(sel.slice(1)) : this.localName === sel; }
  querySelectorAll(sel) {
    return this.children.flatMap(c => [...(c._matches(sel) ? [c] : []), ...c.querySelectorAll(sel)]);
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}

/** As in a browser: the event goes up from its target until the root. */
function fire(target, type, init = {}) {
  const event = { type, target, shiftKey: false, defaultPrevented: false, ...init };
  event.preventDefault = () => { event.defaultPrevented = true; };
  event.stopPropagation = () => {};
  for (let n = target; n; n = n.parentNode) for (const fn of n.listeners.get(type) ?? []) fn(event);
  return event;
}

Object.assign(globalThis, {
  window: { addEventListener() {}, removeEventListener() {} },
  document: {
    createElement: tag => new StubElement(tag),
    createElementNS: (ns, tag) => new StubElement(tag),
    createTextNode: text => new StubText(text),
  },
  requestAnimationFrame: () => 1,
  cancelAnimationFrame: () => {},
});

const { createObservabilityUI } = await import('../index.mjs');

const snapshot = {
  scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'idle', children: [
    { id: 'a', label: 'a', kind: 'coglet', status: 'running' },
    { id: 'b', label: 'b', kind: 'coglet', status: 'running' },
  ] },
};

function withTable(act) {
  const container = new StubElement('div');
  const ui = createObservabilityUI(container, { overview: true });
  try {
    ui.update(snapshot);
    const grid = container.querySelector('.tp-grid');
    const focus = [];
    grid.focus = options => focus.push(options);
    const row = id => container.querySelectorAll('.tp-row').find(r => r.dataset.nodeId === id);
    const selected = () => ['a', 'b'].filter(id => row(id).getAttribute('aria-selected') === 'true');
    act({ container, row, selected, focus });
  } finally {
    ui.destroy();
  }
}

test('a press with Shift on a row is prevented, and the table takes the focus', () => {
  withTable(({ row, focus }) => {
    const name = row('a').querySelector('.tp-name');
    for (const target of [row('a'), name.parentNode, name]) {
      assert.equal(fire(target, 'mousedown', { shiftKey: true }).defaultPrevented, true);
    }
    assert.deepEqual(focus, Array(3).fill({ preventScroll: true, focusVisible: false }));
  });
});

test('a plain press is left to the browser, so that dragging selects text', () => {
  withTable(({ row, focus }) => {
    assert.equal(fire(row('a').children[0], 'mousedown').defaultPrevented, false);
    assert.equal(fire(row('a').children[0], 'mousedown', { ctrlKey: true }).defaultPrevented, false);
    assert.deepEqual(focus, []);
  });
});

test('a press with Shift outside the rows is left to the browser', () => {
  withTable(({ container, focus }) => {
    for (const part of ['.tp-body', '.tp-head', '.tp-summary']) {
      assert.equal(fire(container.querySelector(part), 'mousedown', { shiftKey: true }).defaultPrevented, false, part);
    }
    assert.deepEqual(focus, []);
  });
});

test('Shift-click still toggles the row into the selection and out of it', () => {
  withTable(({ row, selected }) => {
    const press = (id, shiftKey) => {
      const target = row(id).children[0];
      fire(target, 'mousedown', { shiftKey });
      fire(target, 'click', { shiftKey });
    };
    press('a', false);
    assert.deepEqual(selected(), ['a']);
    press('b', true);
    assert.deepEqual(selected(), ['a', 'b']);
    press('b', true);
    assert.deepEqual(selected(), ['a']);
  });
});
