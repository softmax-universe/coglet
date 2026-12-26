// Switching from the map to the table brings the one selected row into view.
import assert from 'node:assert/strict';
import test from 'node:test';

// The DOM stub of row-press.test.mjs.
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

const ROW = 22, HEIGHT = 220;
const SEEN = HEIGHT - ROW - 4; // the head covers one row
const name = i => `k${String(i).padStart(2, '0')}`;
// Enough rows that the tree starts with the branch of `deep` folded.
const snapshot = {
  scope: 's', root: { id: 'root', label: 'root', kind: 'group', status: 'running', children: [
    ...Array.from({ length: 80 }, (_, i) => ({ id: name(i), label: name(i), kind: 'coglet', status: i === 70 ? 'idle' : 'running' })),
    { id: 'last', label: 'zz', kind: 'group', status: 'running', children: [{ id: 'deep', label: 'deep', kind: 'coglet', status: 'running' }] },
  ] },
};

/** The page with the map shown; the table was never scrolled. */
function withPage(shape, act, shown = snapshot) {
  const container = new StubElement('div');
  const ui = createObservabilityUI(container, {});
  try {
    ui.update(shown);
    const grid = container.querySelector('.tp-grid');
    Object.assign(grid, { clientHeight: HEIGHT, scrollTop: 0 });
    const view = container.querySelector('.obs-view-toggle');
    const toggle = () => view.listeners.get('click').forEach(fn => fn({}));
    const press = text => container.querySelectorAll('button').find(b => b.textContent === text)
      .listeners.get('click').forEach(fn => fn({}));
    press(shape);
    const table = container.querySelector('.obs-table');
    assert.equal(table.hidden, true, 'the map is shown');
    /** Where the row is drawn, if it is drawn. */
    const rowTop = (id) => {
      const row = container.querySelectorAll('.tp-row').find(r => r.dataset.nodeId === id);
      return row && Number(/translateY\((\d+)px\)/.exec(row.style.transform)[1]);
    };
    const inView = (id) => {
      const top = rowTop(id);
      return top !== undefined && top >= grid.scrollTop && top + ROW <= grid.scrollTop + SEEN;
    };
    act({ ui, grid, toggle, press, rowTop, inView });
  } finally {
    ui.destroy();
  }
}

for (const shape of ['Tree', 'List']) {
  test(`${shape}: a row selected on the map far down is in view in the table`, () => {
    for (const id of [name(60), 'deep']) {
      withPage(shape, ({ ui, grid, toggle, rowTop, inView }) => {
        ui.select(id);
        toggle();
        assert.ok(inView(id), `${id} at ${rowTop(id)}, scrolled to ${grid.scrollTop}`);
        assert.equal(grid.scrollTop, rowTop(id) + ROW - SEEN, 'just far enough');
      });
    }
  });

  test(`${shape}: the table scrolls up to the row, and not at all if the row is in view`, () => {
    withPage(shape, ({ ui, grid, toggle, rowTop, inView }) => {
      ui.select(name(30));
      toggle();
      const top = rowTop(name(30));
      for (const [from, to] of [[top + 500, top], [top - 40, top - 40]]) {
        toggle();
        grid.scrollTop = from;
        toggle();
        assert.equal(grid.scrollTop, to);
        assert.ok(inView(name(30)));
      }
    });
  });

  test(`${shape}: a later update leaves a scrolled table where the person put it`, () => {
    withPage(shape, ({ ui, grid, toggle }) => {
      ui.select(name(60));
      toggle();
      grid.scrollTop = 0;
      ui.update(snapshot);
      assert.equal(grid.scrollTop, 0);
    });
  });
}

for (const shape of ['Tree', 'List']) {
  test(`${shape}: 'Up to' brings the parent's row into view in a table scrolled far down`, () => {
    for (const [child, parent, label, from] of [[name(60), 'root', 'root', 1500], ['deep', 'last', 'zz', 0]]) {
      withPage(shape, ({ ui, grid, toggle, press, rowTop, inView }) => {
        toggle();
        ui.select(child);
        grid.scrollTop = from;
        press(`Up to ${label} ↖`);
        assert.ok(inView(parent), `${parent} at ${rowTop(parent)}, scrolled to ${grid.scrollTop}`);
      });
    }
  });
}

// An idle coglet far down with one at work inside it: 'Active only' shows the child in a list, but not the parent.
const idleParent = structuredClone(snapshot);
idleParent.root.children[70].children = [{ id: 'kid', label: 'kid', kind: 'coglet', status: 'running' }];

for (const [shape, status] of [['List', 'running'], ['Tree', 'idle']]) {
  test(`${shape}: 'Up to' shows a parent that 'Active only' hides`, () => {
    const shown = structuredClone(idleParent);
    shown.root.children[70].children[0].status = status;
    withPage(shape, ({ ui, grid, toggle, press, rowTop, inView }) => {
      toggle();
      ui.select('kid');
      press('Active only');
      grid.scrollTop = 0;
      assert.equal(rowTop(name(70)), undefined, 'the parent has no row');
      press(`Up to ${name(70)} ↖`);
      assert.ok(inView(name(70)), `at ${rowTop(name(70))}, scrolled to ${grid.scrollTop}`);
    }, shown);
  });
}

test("a selected row that 'Active only' leaves out changes neither the filter nor the scroll", () => {
  withPage('List', ({ ui, grid, toggle, press, rowTop }) => {
    press('Active only');
    ui.select(name(70));
    grid.scrollTop = 44;
    toggle();
    assert.equal(grid.scrollTop, 44);
    assert.equal(rowTop(name(70)), undefined);
    press('Active only'); // off again, so that it was still on
    assert.notEqual(rowTop(name(2)), undefined);
  });
});
