import assert from 'node:assert/strict';
import test from 'node:test';
import { createCanvas } from '../canvas.mjs';
import { normalizeSnapshot } from '../model.mjs';

// Only what canvas.mjs needs to draw a scene and move the camera.
class Node {
  constructor(tag) {
    Object.assign(this, { tagName: tag, attrs: {}, children: [], parentNode: null, style: {}, dataset: {}, text: '' });
    this.classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
  }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; }
  set textContent(v) { this.text = String(v); this.children = []; }
  get textContent() { return this.text + this.children.map(c => c.textContent).join(''); }
  get firstChild() { return this.children[0] || null; }
  append(...kids) { for (const k of kids) { k.parentNode = this; this.children.push(k); } }
  replaceChildren(...kids) { this.children = []; this.append(...kids); }
  addEventListener() {}
  getBoundingClientRect() { return { left: 0, top: 0, width: 1200, height: 800 }; }
}

const all = (node, pred, out = []) => {
  if (pred(node)) out.push(node);
  for (const c of node.children) all(c, pred, out);
  return out;
};
const hidden = (el) => {
  for (let n = el; n; n = n.parentNode) if (n.style.display === 'none' || n.getAttribute('opacity') === '0') return true;
  return false;
};

const LONG = `Can't read Cogora now. This is what was there at noon, ${'and so on '.repeat(20)}end`;
const leaf = id => ({ id, label: id });
const snapshot = () => normalizeSnapshot({
  scope: 'headers',
  root: { id: 'root', label: 'Root', subtitle: 'root counts', children: [
    { id: 'group', kind: 'group', label: 'Group', subtitle: 'group fault', children: [
      { id: 'deep', kind: 'group', label: 'Deep', subtitle: LONG, children: [
        { id: 'parts', kind: 'coglet', label: 'Parts', subtitle: 'parts words', children: [leaf('a')] },
        { id: 'loaded', kind: 'coglet', label: 'Loaded', subtitle: 'loaded words', load: {}, children: [leaf('b')] },
      ] },
    ] },
  ] },
});

function draw(t, overview, extra = {}) {
  const before = { ...globalThis };
  const frames = [];
  Object.assign(globalThis, {
    document: { createElement: tag => new Node(tag), createElementNS: (_ns, tag) => new Node(tag) },
    window: { addEventListener() {}, removeEventListener() {} },
    requestAnimationFrame: cb => frames.push(cb),
    cancelAnimationFrame() {},
    setTimeout: () => 1,
    clearTimeout() {},
  });
  t.after(() => {
    for (const k of ['document', 'window', 'requestAnimationFrame', 'cancelAnimationFrame', 'setTimeout', 'clearTimeout']) {
      globalThis[k] = before[k];
    }
  });
  const rootEl = new Node('div');
  rootEl.classList = { add() {}, remove() {} };
  const canvas = createCanvas(rootEl, 't', { overview, onZoomChange() {}, onSelectionChange() {}, ...extra });
  canvas.setModel(snapshot(), true);
  const card = id => all(rootEl, n => n.dataset.nodeId === id)[0];
  return {
    canvas, card,
    zoomTo(z) { canvas.zoomBy(z / canvas.getCamera().z); for (const cb of frames.splice(0)) cb(0); },
    /** The texts of one card, not of the cards inside it, that show these words. */
    shown(id, words) {
      const own = el => { for (let n = el; n; n = n.parentNode) if (n.dataset.nodeId) return n.dataset.nodeId === id; return false; };
      return all(card(id), n => n.tagName === 'text' && n.textContent.startsWith(words) && own(n) && !hidden(n));
    },
  };
}

const CARDS = [['root', 'root counts'], ['group', 'group fault'], ['deep', 'Can\'t read Cogora']];

for (const overview of [true, false]) {
  test(`cards with cards inside show their summary line once (${overview ? 'overview' : 'zoomed in'})`, (t) => {
    const map = draw(t, overview);
    if (!overview) map.zoomTo(1);
    for (const [id, words] of CARDS) {
      const texts = map.shown(id, words);
      assert.equal(texts.length, 1, id);
      const y = Number(texts[0].getAttribute('y'));
      assert.ok(y > 34 && y < 70, `${id}: between the address and the first row`);
    }
  });
}

test('a long header line is cut and kept whole in the card tooltip', (t) => {
  const map = draw(t, true);
  const [text] = map.shown('deep', 'Can\'t read');
  assert.match(text.textContent, /…$/);
  assert.ok(map.card('deep').firstChild.textContent.includes(LONG));
});

test('the collapsed summary and the header line are not both shown', (t) => {
  const map = draw(t, false);
  for (const z of [0.3, 0.5, 0.52, 0.55, 0.61, 1]) {
    map.zoomTo(z);
    assert.equal(map.shown('group', 'group fault').length, 1, `at ${z}`);
  }
});

test('a compact card shows its summary line once, before and after its parts show', (t) => {
  const map = draw(t, true);
  for (const z of [1, 1.9, 2, 2.2, 3]) {
    map.zoomTo(z);
    assert.equal(map.shown('parts', 'parts words').length, 1, `at ${z}`);
  }
  assert.equal(map.shown('loaded', 'loaded words').length, 1, 'load numbers take the compact face');
  map.zoomTo(1);
  assert.equal(map.shown('loaded', 'loaded words').length, 0, 'no parts shown');
  map.zoomTo(1.75);
  assert.equal(map.shown('loaded', 'loaded words').length, 1, 'as soon as the parts show');
});

test('badges of a compact card never lie over its header line', (t) => {
  const renderCardBadges = () => Object.assign(new Node('div'), { childElementCount: 1 });
  const map = draw(t, true, { renderCardBadges });
  for (const z of [1, 1.75, 1.9, 2, 2.2, 3]) {
    map.zoomTo(z);
    for (const [id, words] of [['parts', 'parts words'], ['loaded', 'loaded words']]) {
      const badges = map.card(id).children.find(n => n.tagName === 'foreignObject');
      const header = map.shown(id, words).filter(el => el.getAttribute('y') === '46');
      assert.ok(hidden(badges) || header.length === 0, `${id} at ${z}`);
    }
  }
  map.zoomTo(3);
  assert.equal(map.shown('loaded', 'loaded words').length, 1);
});
