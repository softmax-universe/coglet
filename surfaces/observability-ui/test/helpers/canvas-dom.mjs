class FakeClassList {
  constructor() { this.set = new Set(); }
  add(...c) { c.forEach(x => this.set.add(x)); }
  remove(...c) { c.forEach(x => this.set.delete(x)); }
  contains(c) { return this.set.has(c); }
  toggle(c, force) {
    const on = force === undefined ? !this.set.has(c) : !!force;
    if (on) this.set.add(c); else this.set.delete(c);
    return on;
  }
}

class FakeNode {
  constructor(tag) {
    this.tagName = tag;
    this.attrs = new Map();
    this.children = [];
    this.parentNode = null;
    this.listeners = new Map(); // type -> [{fn, capture}]
    this.classList = new FakeClassList();
    this.style = {};
    this.dataset = {};
    this.hidden = false;
    this._text = '';
    this.captured = new Set();
    this.rect = { left: 0, top: 0, width: 1200, height: 800 };
  }
  setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'class') this.className = String(v); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  set className(v) { this.classList = new FakeClassList(); String(v).split(/\s+/).filter(Boolean).forEach(c => this.classList.add(c)); }
  get className() { return [...this.classList.set].join(' '); }
  set textContent(v) { this._text = String(v); this.children = []; }
  get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
  append(...kids) {
    for (const k of kids) {
      if (typeof k === 'string') continue;
      if (k.parentNode) k.parentNode.children = k.parentNode.children.filter(c => c !== k);
      k.parentNode = this; this.children.push(k);
    }
  }
  replaceChildren(...kids) {
    for (const c of this.children) c.parentNode = null;
    this.children = [];
    this.append(...kids);
  }
  remove() {
    if (this.parentNode) this.parentNode.children = this.parentNode.children.filter(c => c !== this);
    this.parentNode = null;
  }
  get firstChild() { return this.children[0] || null; }
  get childElementCount() { return this.children.length; }
  addEventListener(type, fn, opts) {
    const capture = opts === true || !!(opts && opts.capture);
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push({ fn, capture });
  }
  removeEventListener(type, fn) {
    const l = this.listeners.get(type);
    if (l) this.listeners.set(type, l.filter(x => x.fn !== fn));
  }
  closest(sel) {
    const cls = sel.startsWith('.') ? sel.slice(1) : null;
    for (let n = this; n; n = n.parentNode) if (cls && n.classList.contains(cls)) return n;
    return null;
  }
  getBoundingClientRect() { return { ...this.rect }; }
  setPointerCapture(id) { this.captured.add(id); }
  releasePointerCapture(id) { this.captured.delete(id); }
  hasPointerCapture(id) { return this.captured.has(id); }
  click() { return this.dispatch('click', {}); }
  /** Dispatch with capture-phase listeners first, then bubble to ancestors. */
  dispatch(type, init = {}) {
    const ev = {
      type, target: this, button: 0, shiftKey: false, metaKey: false, ctrlKey: false,
      defaultPrevented: false, stopped: false,
      preventDefault() { this.defaultPrevented = true; },
      stopPropagation() { this.stopped = true; },
      ...init,
    };
    const path = [];
    for (let n = this; n; n = n.parentNode) path.push(n);
    for (const n of [...path].reverse()) {
      for (const l of [...(n.listeners.get(type) || [])]) if (l.capture) l.fn.call(n, ev);
      if (ev.stopped) return ev;
    }
    for (const n of path) {
      ev.currentTarget = n;
      for (const l of [...(n.listeners.get(type) || [])]) if (!l.capture) l.fn.call(n, ev);
      if (ev.stopped) break;
    }
    return ev;
  }
}

const walk = (node, fn) => { fn(node); node.children.forEach(c => walk(c, fn)); };
const findAll = (root, pred) => { const out = []; walk(root, n => { if (pred(n)) out.push(n); }); return out; };

export { FakeClassList, FakeNode, walk, findAll };
