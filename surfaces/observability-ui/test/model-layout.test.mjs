import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeSnapshot } from '../model.mjs';

// ---------- helpers ----------
const node = (id, extra = {}) => ({ id, ...extra });

/** Build a chain root -> a(d1) -> b(d2) -> c(d3) -> d(d4) -> e(d5) plus a few siblings. */
function deepSnapshot(extra = {}) {
  return {
    scope: 'test',
    root: node('root', {
      children: [
        node('a', {
          children: [
            node('b', {
              children: [
                node('c', { children: [node('d', { children: [node('e')] })] }),
              ],
            }),
          ],
        }),
        node('a2'),
      ],
    }),
    edges: [],
    ...extra,
  };
}

const edge = (id, source, target, extra = {}) => ({ id, source, target, stream: 'data', ...extra });
const tierOf = (snap, e) => normalizeSnapshot({ ...snap, edges: [e] }).edges[0].tier;

function overlaps(a, b) {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

const EPS = 1e-6;

// ---------- edge tier inference ----------
test('edge tier is inferred from the deeper endpoint: depth>=4 -> 2, depth>=2 -> 1, else 0', () => {
  const snap = deepSnapshot();
  // depths: root 0, a 1, a2 1, b 2, c 3, d 4, e 5
  assert.equal(tierOf(snap, edge('t0', 'root', 'a')), 0, 'max depth 1');
  assert.equal(tierOf(snap, edge('t0b', 'a', 'a2')), 0, 'max depth 1 (siblings)');
  assert.equal(tierOf(snap, edge('t1', 'a', 'b')), 1, 'max depth 2');
  assert.equal(tierOf(snap, edge('t1b', 'a2', 'c')), 1, 'max depth 3');
  assert.equal(tierOf(snap, edge('t2', 'a', 'd')), 2, 'max depth 4');
  assert.equal(tierOf(snap, edge('t2b', 'c', 'e')), 2, 'max depth 5');
});

test('edge tier uses max of both endpoint depths regardless of direction', () => {
  const snap = deepSnapshot();
  assert.equal(tierOf(snap, edge('f', 'd', 'a')), 2);
  assert.equal(tierOf(snap, edge('r', 'a', 'd')), 2);
});

test('externals and substrates sit at depth 1 for tier inference', () => {
  const snap = deepSnapshot({
    externals: [node('ext')],
    substrates: [node('sub')],
  });
  assert.equal(tierOf(snap, edge('x0', 'ext', 'a')), 0);
  assert.equal(tierOf(snap, edge('x1', 'ext', 'b')), 1);
  assert.equal(tierOf(snap, edge('x2', 'sub', 'd')), 2);
});

test('explicit integer tier 0..2 overrides inference', () => {
  const snap = deepSnapshot();
  assert.equal(tierOf(snap, edge('o0', 'a', 'e', { tier: 0 })), 0);
  assert.equal(tierOf(snap, edge('o1', 'a', 'e', { tier: 1 })), 1);
  assert.equal(tierOf(snap, edge('o2', 'root', 'a', { tier: 2 })), 2);
});

test('out-of-range or non-integer explicit tier is ignored in favour of inference', () => {
  const snap = deepSnapshot();
  for (const bad of [-1, 3, 99, 1.5, NaN, Infinity, '1', null, true, {}]) {
    assert.equal(tierOf(snap, edge('bad', 'a', 'e', { tier: bad })), 2, `tier=${String(bad)} on deep edge`);
    assert.equal(tierOf(snap, edge('bad', 'root', 'a', { tier: bad })), 0, `tier=${String(bad)} on shallow edge`);
  }
});

// ---------- stream / weight / duplicate edge ----------
test("unknown or missing edge stream falls back to 'data'; valid streams are kept", () => {
  const snap = deepSnapshot();
  const streamOf = stream => normalizeSnapshot({ ...snap, edges: [{ id: 's', source: 'root', target: 'a', stream }] }).edges[0].stream;
  assert.equal(streamOf('bogus'), 'data');
  assert.equal(streamOf(undefined), 'data');
  assert.equal(streamOf(null), 'data');
  assert.equal(streamOf(42), 'data');
  for (const s of ['data', 'policy', 'patches', 'exceptions']) assert.equal(streamOf(s), s);
});

test('non-finite edge weight throws; finite or absent weight is accepted', () => {
  const snap = deepSnapshot();
  for (const weight of [NaN, Infinity, -Infinity, '3', null]) {
    assert.throws(
      () => normalizeSnapshot({ ...snap, edges: [edge('w', 'root', 'a', { weight })] }),
      /weight must be finite/,
      `weight=${String(weight)}`,
    );
  }
  assert.doesNotThrow(() => normalizeSnapshot({ ...snap, edges: [edge('w', 'root', 'a', { weight: 0 })] }));
  assert.doesNotThrow(() => normalizeSnapshot({ ...snap, edges: [edge('w', 'root', 'a', { weight: -2.5 })] }));
  assert.doesNotThrow(() => normalizeSnapshot({ ...snap, edges: [edge('w', 'root', 'a')] }));
});

test('duplicate edge id throws', () => {
  const snap = deepSnapshot();
  assert.throws(
    () => normalizeSnapshot({ ...snap, edges: [edge('dup', 'root', 'a'), edge('dup', 'a', 'a2')] }),
    /Duplicate edge id: dup/,
  );
});

test('edges without ids get unique generated ids; non-object edge and dangling endpoints throw', () => {
  const snap = deepSnapshot();
  const m = normalizeSnapshot({
    ...snap,
    edges: [{ source: 'root', target: 'a' }, { source: 'a', target: 'a2' }],
  });
  assert.deepEqual(m.edges.map(e => e.id), ['edge-0', 'edge-1']);
  assert.throws(() => normalizeSnapshot({ ...snap, edges: [null] }), /Edge must be an object/);
  assert.throws(() => normalizeSnapshot({ ...snap, edges: [edge('d', 'root', 'nope')] }), /Dangling edge endpoint on d/);
  assert.throws(() => normalizeSnapshot({ ...snap, edges: [edge('d', 'nope', 'root')] }), /Dangling edge endpoint on d/);
});

// ---------- cycle / duplicate node refusal ----------
test('duplicate node ids are refused across siblings, nesting, and root/externals/substrates', () => {
  const sibling = { scope: 's', root: node('r', { children: [node('x'), node('x')] }) };
  assert.throws(() => normalizeSnapshot(sibling), /Duplicate node id: x/);

  const crossBranch = {
    scope: 's',
    root: node('r', { children: [node('p', { children: [node('x')] }), node('q', { children: [node('x')] })] }),
  };
  assert.throws(() => normalizeSnapshot(crossBranch), /Duplicate node id: x/);

  assert.throws(
    () => normalizeSnapshot({ scope: 's', root: node('r'), externals: [node('r')] }),
    /Duplicate node id: r/,
  );
  assert.throws(
    () => normalizeSnapshot({ scope: 's', root: node('r'), externals: [node('e')], substrates: [node('e')] }),
    /Duplicate node id: e/,
  );
});

test('a node nested inside itself (cycle by repeated id) is refused', () => {
  const selfNested = { scope: 's', root: node('r', { children: [node('r')] }) };
  assert.throws(() => normalizeSnapshot(selfNested), /Cycle detected at node r/);

  // A genuinely cyclic object graph must also be refused rather than recursing forever.
  const a = node('a');
  const b = node('b', { children: [a] });
  a.children = [b];
  assert.throws(() => normalizeSnapshot({ scope: 's', root: a }), /Cycle detected at node a/);
});

test('invalid node shapes and missing ids are refused', () => {
  assert.throws(() => normalizeSnapshot({ scope: 's', root: node('r', { children: [null] }) }), /Node must be an object/);
  assert.throws(() => normalizeSnapshot({ scope: 's', root: node('r', { children: [{ id: '  ' }] }) }), /non-empty string id/);
  assert.throws(() => normalizeSnapshot({ scope: 's', root: node('r', { children: [{ id: 7 }] }) }), /non-empty string id/);
  assert.throws(() => normalizeSnapshot({ scope: 's' }), /root/);
});

// ---------- VALID_KINDS fallback ----------
test('invalid or missing node kind falls back by depth: 0 cogent, 1 coglet, 2 group, >=3 coglet', () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', {
      kind: 'bogus',
      children: [node('d1', {
        kind: 42,
        children: [node('d2', {
          children: [node('d3', { kind: 'nonsense', children: [node('d4')] })],
        })],
      })],
    }),
  });
  assert.equal(model.nodes.get('r').kind, 'cogent');
  assert.equal(model.nodes.get('d1').kind, 'coglet');
  assert.equal(model.nodes.get('d2').kind, 'group');
  assert.equal(model.nodes.get('d3').kind, 'coglet');
  assert.equal(model.nodes.get('d4').kind, 'coglet');
});

test('valid kinds are preserved at any depth', () => {
  const kinds = ['cogent', 'group', 'coglet', 'leaf', 'external', 'substrate', 'location'];
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', { kind: 'location', children: kinds.map(k => node(`k-${k}`, { kind: k })) }),
  });
  assert.equal(model.nodes.get('r').kind, 'location');
  for (const k of kinds) assert.equal(model.nodes.get(`k-${k}`).kind, k);
});

test("externals/substrates default kind to 'external'/'substrate' but honour a valid explicit kind", () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r'),
    externals: [node('e1'), node('e2', { kind: 'location' }), node('e3', { kind: 'bogus' })],
    substrates: [node('s1'), node('s2', { kind: 'leaf' })],
  });
  assert.equal(model.nodes.get('e1').kind, 'external');
  assert.equal(model.nodes.get('e2').kind, 'location');
  assert.equal(model.nodes.get('e3').kind, 'external');
  assert.equal(model.nodes.get('s1').kind, 'substrate');
  assert.equal(model.nodes.get('s2').kind, 'leaf');
});

// ---------- load defaults ----------
test('load maxTokens/maxRuns default to 35000/60 when absent, non-finite, zero, or negative', () => {
  const loadOf = load => normalizeSnapshot({ scope: 's', root: node('r', { load }) }).nodes.get('r').load;

  assert.deepEqual(loadOf({}), { tokensPerMin: null, runsPerMin: null, maxTokens: 35000, maxRuns: 60 });
  for (const bad of [0, -5, NaN, Infinity, '100', null]) {
    const l = loadOf({ maxTokens: bad, maxRuns: bad });
    assert.equal(l.maxTokens, 35000, `maxTokens=${String(bad)}`);
    assert.equal(l.maxRuns, 60, `maxRuns=${String(bad)}`);
  }
});

test('load keeps finite positive maxima and rates; non-finite rates become null', () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', { load: { tokensPerMin: 1200, runsPerMin: 3.5, maxTokens: 5000, maxRuns: 9 } }),
    externals: [node('e', { load: { tokensPerMin: NaN, runsPerMin: 'x' } })],
  });
  assert.deepEqual(model.nodes.get('r').load, { tokensPerMin: 1200, runsPerMin: 3.5, maxTokens: 5000, maxRuns: 9 });
  assert.deepEqual(model.nodes.get('e').load, { tokensPerMin: null, runsPerMin: null, maxTokens: 35000, maxRuns: 60 });
});

test('missing or non-object load normalizes to null', () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', { children: [node('a'), node('b', { load: 'heavy' }), node('c', { load: null })] }),
  });
  assert.equal(model.nodes.get('r').load, null);
  assert.equal(model.nodes.get('a').load, null);
  assert.equal(model.nodes.get('b').load, null);
  assert.equal(model.nodes.get('c').load, null);
});

// ---------- addresses ----------
test("externals and substrates get 'External.' / 'Substrate.' address prefixes", () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', { label: 'Acme' }),
    externals: [node('e1', { segment: 'OperatorCli' }), node('e2', { label: 'Web Hook' })],
    substrates: [node('s1', { segment: 'Wal' }), node('s2', { label: 'Object Store', children: [node('s2c', { segment: 'Bucket' })] })],
  });
  assert.equal(model.nodes.get('e1').address, 'External.OperatorCli');
  assert.equal(model.nodes.get('e2').address, 'External.WebHook', 'segment derived from label with whitespace stripped');
  assert.equal(model.nodes.get('s1').address, 'Substrate.Wal');
  assert.equal(model.nodes.get('s2').address, 'Substrate.ObjectStore');
  assert.equal(model.nodes.get('s2c').address, 'Substrate.ObjectStore.Bucket');
  assert.equal(model.nodes.get('r').address, 'Acme');
  assert.deepEqual(model.externals, ['e1', 'e2']);
  assert.deepEqual(model.substrates, ['s1', 's2']);
  // externals/substrates are top-level, not children of root
  assert.equal(model.nodes.get('e1').parentId, null);
  assert.equal(model.nodes.get('s1').parentId, null);
  assert.deepEqual(model.childrenMap.get('r'), []);
});

test('root address falls back through segment -> label -> id', () => {
  const m1 = normalizeSnapshot({ scope: 's', root: node('rid') });
  assert.equal(m1.nodes.get('rid').address, 'rid');
  const m2 = normalizeSnapshot({ scope: 's', root: node('rid', { label: '  My Cogent ' }) });
  assert.equal(m2.nodes.get('rid').address, 'MyCogent');
  const m3 = normalizeSnapshot({ scope: 's', root: node('rid', { label: 'L', segment: ' Seg ' }) });
  assert.equal(m3.nodes.get('rid').address, 'Seg');
});

// ---------- layout invariants ----------
function layoutFixture() {
  const leafKids = n => Array.from({ length: n }, (_, i) => node(`lk${n}-${i}`, { kind: 'leaf' }));
  return {
    scope: 'layout',
    root: node('root', {
      kind: 'cogent',
      children: Array.from({ length: 5 }, (_, i) => node(`dom${i}`, {
        kind: 'coglet',
        children: [
          node(`dom${i}.ctrl`, {
            kind: 'group',
            children: [
              node(`dom${i}.exec`, { kind: 'coglet', children: leafKids(i + 1).map(k => ({ ...k, id: `${k.id}-d${i}` })) }),
              node(`dom${i}.mgr`, { kind: 'coglet' }),
              node(`dom${i}.rcv`, { kind: 'coglet' }),
            ],
          }),
          node(`dom${i}.run`, { kind: 'coglet' }),
        ],
      })),
    }),
    externals: [node('ext1'), node('ext2'), node('ext3')],
    substrates: [node('sub1'), node('sub2')],
  };
}

test('layout: all boxes finite and sibling boxes never overlap', () => {
  const model = normalizeSnapshot(layoutFixture());
  for (const n of model.nodes.values()) {
    for (const v of [n.x, n.y, n.w, n.h]) assert.ok(Number.isFinite(v), `non-finite box on ${n.id}`);
    assert.ok(n.w > 0 && n.h > 0, `empty box on ${n.id}`);
  }
  for (const [pid, kids] of model.childrenMap) {
    for (let i = 0; i < kids.length; i++) {
      for (let j = i + 1; j < kids.length; j++) {
        const a = model.nodes.get(kids[i]);
        const b = model.nodes.get(kids[j]);
        assert.ok(!overlaps(a, b), `siblings ${a.id} and ${b.id} overlap under ${pid}`);
      }
    }
  }
});

test('layout: every child box is contained within its parent box', () => {
  const model = normalizeSnapshot(layoutFixture());
  for (const [pid, kids] of model.childrenMap) {
    const p = model.nodes.get(pid);
    for (const kid of kids) {
      const c = model.nodes.get(kid);
      assert.ok(c.x >= p.x - EPS, `${c.id} left of ${pid}`);
      assert.ok(c.y >= p.y - EPS, `${c.id} above ${pid}`);
      assert.ok(c.x + c.w <= p.x + p.w + EPS, `${c.id} right of ${pid}`);
      assert.ok(c.y + c.h <= p.y + p.h + EPS, `${c.id} below ${pid}`);
    }
  }
});

test('layout: root, side columns, and every node lie inside the world bounds', () => {
  const model = normalizeSnapshot(layoutFixture());
  for (const n of model.nodes.values()) {
    assert.ok(n.x >= 0 && n.y >= 0, `${n.id} has negative origin`);
    assert.ok(n.x + n.w <= model.worldW + EPS, `${n.id} exceeds worldW`);
    assert.ok(n.y + n.h <= model.worldH + EPS, `${n.id} exceeds worldH`);
  }
});

test('layout: externals are left of root, substrates right of root, and neither overlaps root or each other', () => {
  const model = normalizeSnapshot(layoutFixture());
  const root = model.nodes.get('root');
  for (const id of model.externals) {
    const n = model.nodes.get(id);
    assert.ok(n.x + n.w <= root.x, `${id} should be left of root`);
    assert.ok(!overlaps(n, root));
  }
  for (const id of model.substrates) {
    const n = model.nodes.get(id);
    assert.ok(n.x >= root.x + root.w, `${id} should be right of root`);
    assert.ok(!overlaps(n, root));
  }
  const side = [...model.externals, ...model.substrates].map(id => model.nodes.get(id));
  for (let i = 0; i < side.length; i++) {
    for (let j = i + 1; j < side.length; j++) assert.ok(!overlaps(side[i], side[j]), `${side[i].id}/${side[j].id}`);
  }
});

test('layout: side columns have fixed size and are vertically centered in the world', () => {
  const model = normalizeSnapshot(layoutFixture());
  for (const ids of [model.externals, model.substrates]) {
    const boxes = ids.map(id => model.nodes.get(id));
    for (const b of boxes) {
      assert.equal(b.w, 240);
      assert.equal(b.h, 88);
    }
    const top = Math.min(...boxes.map(b => b.y));
    const bottom = Math.max(...boxes.map(b => b.y + b.h));
    assert.ok(Math.abs(top - (model.worldH - bottom)) < EPS, `column not vertically centered: top=${top} bottom gap=${model.worldH - bottom}`);
    // column members share an x and are evenly spaced (88 + 76 gap)
    assert.ok(boxes.every(b => b.x === boxes[0].x));
    for (let i = 1; i < boxes.length; i++) assert.equal(boxes[i].y - boxes[i - 1].y, 88 + 76);
  }
});

test('layout: root is vertically centered in the world', () => {
  const model = normalizeSnapshot(layoutFixture());
  const root = model.nodes.get('root');
  assert.ok(Math.abs(root.y - (model.worldH - (root.y + root.h))) < EPS);
});

test('layout: a short side column is centered even when the other column/root is taller', () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r'),
    externals: [node('e1'), node('e2'), node('e3'), node('e4')],
    substrates: [node('s1')],
  });
  const sub = model.nodes.get('s1');
  assert.ok(Math.abs(sub.y + sub.h / 2 - model.worldH / 2) < EPS, 'single substrate centered');
  const ext = model.externals.map(id => model.nodes.get(id));
  const mid = (Math.min(...ext.map(b => b.y)) + Math.max(...ext.map(b => b.y + b.h))) / 2;
  assert.ok(Math.abs(mid - model.worldH / 2) < EPS, 'external column centered');
});

test('layout: without externals/substrates, world width shrinks and root starts at the margin', () => {
  const bare = normalizeSnapshot({ scope: 's', root: node('r') });
  const withSide = normalizeSnapshot({ scope: 's', root: node('r'), externals: [node('e')], substrates: [node('s')] });
  const r = bare.nodes.get('r');
  assert.equal(r.x, 80);
  assert.equal(bare.worldW, r.x + r.w + 80);
  assert.ok(withSide.worldW > bare.worldW);
  assert.equal(withSide.nodes.get('r').x, 80 + 240 + 240);
});

test('layout is deterministic for identical input', () => {
  const a = normalizeSnapshot(layoutFixture());
  const b = normalizeSnapshot(layoutFixture());
  assert.equal(a.worldW, b.worldW);
  assert.equal(a.worldH, b.worldH);
  for (const [id, n] of a.nodes) {
    const m = b.nodes.get(id);
    assert.deepEqual([n.x, n.y, n.w, n.h], [m.x, m.y, m.w, m.h], id);
  }
});

// ---------- large groups ----------
/** Shaped like the app's snapshot: four groups under the root, one external, two substrates. */
function appSnapshot(cloud) {
  const group = (id, count) => node(id, {
    kind: 'group',
    children: Array.from({ length: count }, (_, i) => node(`${id}.${i}`, { kind: 'coglet' })),
  });
  return {
    scope: 's',
    root: node('softmax', { kind: 'cogent', children: [group('local', 3), group('cloud', cloud), group('runtime', 1), group('surfaces', 5)] }),
    externals: [node('ext')],
    substrates: [node('sub1'), node('sub2')],
  };
}

const cardsOf = (model, id) => model.childrenMap.get(id).map(k => model.nodes.get(k));
// Cards in the first row: a centred last row has places of its own.
const columnsOf = (model, id) => cardsOf(model, id).filter((c, _, all) => c.y === all[0].y).length;

test('layout: with a group of 200 the whole world fits a 1216x682 window at the lowest zoom', () => {
  const model = normalizeSnapshot(appSnapshot(200));
  // 32 px of padding on each side, as Fit leaves; 0.14 is the lowest zoom of the map unless Fit needs less.
  const zoom = Math.min((1216 - 64) / model.worldW, (682 - 64) / model.worldH);
  assert.ok(zoom >= 0.14, `${model.worldW}x${model.worldH} fits only at ${zoom}`);

  const cards = [...model.nodes.values()].filter(n => !model.childrenMap.get(n.id).length);
  assert.equal(cards.length, 212);
  for (let i = 0; i < cards.length; i++) {
    for (let j = i + 1; j < cards.length; j++) assert.ok(!overlaps(cards[i], cards[j]), `${cards[i].id}/${cards[j].id}`);
  }
  const cloud = model.nodes.get('cloud');
  for (const c of cardsOf(model, 'cloud')) {
    assert.ok(c.x >= cloud.x && c.y >= cloud.y && c.x + c.w <= cloud.x + cloud.w && c.y + c.h <= cloud.y + cloud.h, `${c.id} in cloud`);
  }
});

test('layout: a group of up to 25 keeps at most 5 columns; a larger one grows with its size', () => {
  for (const [count, cols] of [[1, 1], [4, 4], [5, 5], [6, 5], [25, 5], [26, 6], [36, 6], [37, 7], [200, 15], [1000, 32]]) {
    assert.equal(columnsOf(normalizeSnapshot(appSnapshot(count)), 'cloud'), cols, `${count} cards`);
  }
  // The places of a group of 25 as they have always been: 5 by 5 cards of 248x96, 88 apart.
  const model = normalizeSnapshot(appSnapshot(25));
  const cloud = model.nodes.get('cloud');
  assert.deepEqual([cloud.w, cloud.h], [1680, 968]);
  assert.deepEqual(
    cardsOf(model, 'cloud').map(c => [c.x - cloud.x, c.y - cloud.y]),
    Array.from({ length: 25 }, (_, i) => [44 + (i % 5) * 336, 70 + Math.floor(i / 5) * 184]),
  );
});

// ---------- _lod2Container compaction ----------
test('_lod2Container: depth>=3 coglet whose children are all leaves is compacted into one card', () => {
  const model = normalizeSnapshot(layoutFixture());
  const exec = model.nodes.get('dom3.exec'); // depth 3, kind coglet, 4 leaf children
  assert.equal(exec.depth, 3);
  assert.equal(exec._lod2Container, true);
  const kids = model.childrenMap.get('dom3.exec').map(id => model.nodes.get(id));
  assert.equal(kids.length, 4);
  // 4 children -> ceil(sqrt(4)) = 2 columns x 2 rows; every cell identical size, no overlaps, inside parent
  const [first] = kids;
  for (const k of kids) {
    assert.ok(Math.abs(k.w - first.w) < EPS && Math.abs(k.h - first.h) < EPS, 'uniform cells');
    assert.ok(k.w > 0 && k.h > 0);
  }
  assert.equal(new Set(kids.map(k => k.x)).size, 2, 'two columns');
  assert.equal(new Set(kids.map(k => k.y)).size, 2, 'two rows');
  // container is at least the leaf-card size
  assert.ok(exec.w >= 248 && exec.h >= 96);
});

test('_lod2Container: column count is capped at 3 and rows grow instead', () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', {
      children: [node('c1', {
        children: [node('g', {
          children: [node('co', {
            kind: 'coglet',
            children: Array.from({ length: 9 }, (_, i) => node(`l${i}`)),
          })],
        })],
      })],
    }),
  });
  const co = model.nodes.get('co');
  assert.equal(co.depth, 3);
  assert.equal(co._lod2Container, true);
  const kids = model.childrenMap.get('co').map(id => model.nodes.get(id));
  assert.equal(new Set(kids.map(k => k.x)).size, 3, '3 columns max');
  assert.equal(new Set(kids.map(k => k.y)).size, 3, '9 kids -> 3 rows');
  for (const k of kids) {
    assert.ok(k.x >= co.x - EPS && k.x + k.w <= co.x + co.w + EPS);
    assert.ok(k.y >= co.y - EPS && k.y + k.h <= co.y + co.h + EPS);
  }
});

test('_lod2Container: not applied at depth<3, to non-coglet kinds, or when any child has children', () => {
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', {
      children: [
        // depth-1 coglet with only leaf children: too shallow
        node('shallow', { kind: 'coglet', children: [node('sl1'), node('sl2')] }),
        node('mid', {
          kind: 'coglet',
          children: [node('grp', {
            kind: 'group', // depth 2 group
            children: [
              // depth-3 group with all-leaf children: wrong kind
              node('grp3', { kind: 'group', children: [node('g3a'), node('g3b')] }),
              // depth-3 coglet with a non-leaf child: not all leaves
              node('mixed', { kind: 'coglet', children: [node('m1'), node('m2', { children: [node('m2x')] })] }),
              // depth-3 leaf-kind node with leaf children: wrong kind
              node('leafy', { kind: 'leaf', children: [node('lf1')] }),
            ],
          })],
        }),
      ],
    }),
  });
  assert.equal(model.nodes.get('shallow').depth, 1);
  assert.notEqual(model.nodes.get('shallow')._lod2Container, true);
  assert.notEqual(model.nodes.get('grp3')._lod2Container, true);
  assert.notEqual(model.nodes.get('mixed')._lod2Container, true);
  assert.notEqual(model.nodes.get('leafy')._lod2Container, true);

  // Non-compacted containers still contain their children.
  for (const pid of ['shallow', 'grp3', 'mixed', 'leafy']) {
    const p = model.nodes.get(pid);
    for (const kid of model.childrenMap.get(pid)) {
      const c = model.nodes.get(kid);
      assert.ok(c.x >= p.x - EPS && c.y >= p.y - EPS && c.x + c.w <= p.x + p.w + EPS && c.y + c.h <= p.y + p.h + EPS, `${kid} in ${pid}`);
    }
  }
});

test('leaf sizing: depth>=4 leaves are compact, shallower leaves use the full leaf card', () => {
  // Group parents are never compacted, so depth-4 leaves keep their measured compact size.
  const model = normalizeSnapshot({
    scope: 's',
    root: node('r', {
      children: [node('a', {
        children: [node('b', {
          children: [node('c', {
            kind: 'group',
            children: [node('d', { kind: 'group', children: [node('e')] })],
          })],
        })],
      }), node('a2')],
    }),
  });
  const e = model.nodes.get('e');
  assert.equal(e.depth, 5);
  assert.deepEqual([e.w, e.h], [114, 34]);
  const a2 = model.nodes.get('a2');
  assert.deepEqual([a2.w, a2.h], [248, 96]);
});

test('_lod2Container: leaf cells of a compacted coglet are resized to fit the card, not the compact leaf size', () => {
  const model = normalizeSnapshot(deepSnapshot());
  // d (depth 4, coglet by fallback) has only leaf child e -> compacted; e takes a cell sized from d's card.
  const d = model.nodes.get('d');
  assert.equal(d._lod2Container, true);
  const e = model.nodes.get('e');
  assert.ok(e.x >= d.x - EPS && e.x + e.w <= d.x + d.w + EPS);
  assert.ok(e.y >= d.y - EPS && e.y + e.h <= d.y + d.h + EPS);
  // c contains d, so c is not all-leaf and is not itself compacted
  assert.notEqual(model.nodes.get('c')._lod2Container, true);
});

test('layout: deep non-compacted chain still nests with containment and no overlap', () => {
  const model = normalizeSnapshot(deepSnapshot());
  for (const [pid, kids] of model.childrenMap) {
    const p = model.nodes.get(pid);
    for (const kid of kids) {
      const c = model.nodes.get(kid);
      assert.ok(c.x >= p.x - EPS && c.y >= p.y - EPS && c.x + c.w <= p.x + p.w + EPS && c.y + c.h <= p.y + p.h + EPS, `${kid} in ${pid}`);
    }
  }
});
