'use strict';
// Executable tests for the S3b 2D sketch drawing runtime (Resources/Overlay/draw-engine.js and
// draw-native.js). Run:  node --test apps/softmax-mac/Tests/OverlaySketchJS/
//
// The engine runs under `node:vm` here. That is NOT a sandbox proof: isolation (no network/FS/TCC),
// the 50 ms SIGKILL watchdog and the 64 MB footprint ceiling belong to SoftmaxOverlayWorker and are
// proved by the supervisor's OverlaySandboxTests, not by this file.
//
// Cross-language contract: the golden output and the accept/reject fixture table are read out of
// Tests/OverlayCoreTests/OverlaySketchTests.swift, so Swift and JS are held to the same bytes.

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const root = path.resolve(__dirname, '..', '..');
const resources = path.join(root, 'Resources', 'Overlay');
const swiftTests = fs.readFileSync(path.join(root, 'Tests', 'OverlayCoreTests', 'OverlaySketchTests.swift'), 'utf8');

function freshContext(host) {
  const ctx = vm.createContext(host === undefined ? {} : { __host: host });
  vm.runInContext(fs.readFileSync(path.join(resources, 'draw-engine.js'), 'utf8'), ctx, { filename: 'draw-engine.js' });
  vm.runInContext(fs.readFileSync(path.join(resources, 'draw-native.js'), 'utf8'), ctx, { filename: 'draw-native.js' });
  return ctx;
}

function run(ctx, source, options) {
  ctx.__src = source;
  ctx.__opts = options === undefined ? undefined : JSON.stringify(options);
  return vm.runInContext('__overlayRun(__src, __opts)', ctx);
}

function swiftRawString(marker, name) {
  const begin = swiftTests.indexOf(`// ${marker}-BEGIN`);
  const end = swiftTests.indexOf(`// ${marker}-END`);
  assert.ok(begin >= 0 && end > begin, `${marker} markers present in the Swift tests`);
  const block = swiftTests.slice(begin, end);
  const m = block.match(/#"""\n([\s\S]*?)\n"""#/);
  assert.ok(m, `${name} raw string present`);
  return m[1];
}

// Same script as the Swift golden ("GOLDEN-BEGIN" in OverlaySketchTests.swift).
const GOLDEN_SCRIPT = [
  "d.stroke([[500,500],[2500,1500],[4500,900]],{taper:'both',smooth:true,tone:'coral'});",
  "d.group(()=>{d.rect(500,3000,3000,1500,{fill:'tint',tone:'mint'});d.text(700,3200,'Hello \"q\"',{size:400});});",
  'd.arrow(100,100,900,900);',
  "d.wash(0,0,5000,5000,{shape:'ellipse'});",
  "d.graph(5000,5000,4000,3000,[[0,1],[1,4],[2,2]],{title:'t'});",
  "d.timeline(500,8000,9000,1000,[{t:0,label:'a'},{t:5000,label:'b'}]);"
].join('\n');

const ctx = freshContext();
const Draw = vm.runInContext('OverlayDraw', ctx);

function errorCode(out) {
  const parsed = JSON.parse(out);
  assert.ok(parsed.error, `expected an error envelope, got ${out.slice(0, 120)}`);
  return parsed.error.code;
}

test('golden script output is byte-identical to the Swift golden', () => {
  const golden = swiftRawString('GOLDEN', 'golden');
  assert.equal(run(ctx, GOLDEN_SCRIPT), golden);
});

test('Swift fixture table: validateDocument accepts and rejects the same documents', () => {
  const table = swiftRawString('FIXTURES', 'fixtures').split('\n');
  assert.ok(table.length > 40);
  for (const line of table) {
    const [verdict, name, ...rest] = line.split('|');
    const doc = JSON.parse(rest.join('|'));
    if (verdict === 'ok') {
      assert.equal(Draw.validateDocument(doc), true, `${name} should validate`);
    } else {
      assert.equal(verdict, 'bad');
      assert.throws(() => Draw.validateDocument(doc), (e) => e.name === 'OverlayDrawError', `${name} should be rejected`);
    }
  }
});

test('api surface is frozen and exposes only the closed entry points', () => {
  assert.deepEqual(Object.keys(Draw).sort(), ['KINDS', 'LIMITS', 'TONES', 'createCanvas', 'run', 'serialize', 'validateDocument', 'version']);
  assert.ok(Object.isFrozen(Draw));
  assert.throws(() => { 'use strict'; Draw.run = null; });
  assert.deepEqual([...Draw.TONES], ['ink', 'mint', 'amber', 'coral', 'sky', 'violet', 'grey']);
  assert.equal(Draw.LIMITS.maxMarks, 2048);
  assert.equal(typeof vm.runInContext('__overlayRun', ctx), 'function');
});

test('mark ids m0.. and part ids p1.. are sequential; groups share one part', () => {
  const doc = JSON.parse(run(ctx, `
    d.line(0,0,10,10);
    const g = d.group(() => { d.line(1,1,2,2); d.line(3,3,4,4); });
    d.group(() => {});           // empty group consumes no part id
    d.line(5,5,6,6);
    if (g !== 'p2') throw new Error('group returned ' + g);`));
  assert.deepEqual(doc.marks.map((m) => m.id), ['m0', 'm1', 'm2', 'm3']);
  assert.deepEqual(doc.marks.map((m) => m.part), ['p1', 'p2', 'p2', 'p3']);
  assert.equal(JSON.parse(run(ctx, 'd.group(() => { d.group(() => {}); });')).error.code, 'invalid_argument');
});

test('every kind emits canonical key order with defaults', () => {
  const doc = JSON.parse(run(ctx, `
    d.stroke([[1,1],[2,2]]); d.line(1,1,2,2); d.arrow(1,1,2,2); d.polygon([[0,0],[5,0],[0,5]]);
    d.rect(1,1,2,2); d.ellipse(1,1,2,2); d.circle(100,100,50); d.wash(1,1,2,2); d.text(1,1,'x');
    d.graph(0,0,10,10,[[0,0],[1,1]]); d.timeline(0,0,10,10,[{t:1,label:'e'}]);`));
  assert.deepEqual(doc.marks.map((m) => Object.keys(m).join(',')), [
    'id,part,k,tone,pts,w,taper,smooth',
    'id,part,k,tone,pts,w',
    'id,part,k,tone,pts,w',
    'id,part,k,tone,pts,w,fill',
    'id,part,k,tone,box,w,fill',
    'id,part,k,tone,box,w,fill',
    'id,part,k,tone,box,w,fill',
    'id,part,k,tone,shape,box,alpha',
    'id,part,k,tone,at,text,size',
    'id,part,k,tone,box,style,pts',
    'id,part,k,tone,box,events'
  ]);
  assert.deepEqual(doc.marks[6].box, [50, 50, 100, 100]);   // circle -> ellipse box
  assert.equal(doc.marks[0].tone, 'ink');
  assert.equal(doc.marks[7].tone, 'amber');
});

test('drawing clamps and rounds to the 10000 integer canvas', () => {
  const doc = JSON.parse(run(ctx, `
    d.line(-50, 10050.6, 9999.5, 0.4);
    d.rect(9990, 9990, 500, 500);
    d.rect(5, 5, 0, -3);
    d.stroke([{x: 1.4, y: 2.6}, {x: 3, y: 4}], {width: 9999});`));
  assert.deepEqual(doc.marks[0].pts, [[0, 10000], [10000, 0]]);
  assert.deepEqual(doc.marks[1].box, [9990, 9990, 10, 10]);
  assert.deepEqual(doc.marks[2].box, [5, 5, 1, 1]);
  assert.deepEqual(doc.marks[3].pts, [[1, 3], [3, 4]]);
  assert.equal(doc.marks[3].w, 500);
});

test('long strokes are decimated to 256 points, other point lists are strict', () => {
  const pts = Array.from({ length: 1000 }, (_, i) => [i, i]);
  ctx.__pts = pts;
  const doc = JSON.parse(run(ctx, 'd.stroke(__pts);'));
  assert.equal(doc.marks[0].pts.length, 256);
  assert.deepEqual(doc.marks[0].pts[0], [0, 0]);
  assert.deepEqual(doc.marks[0].pts[255], [999, 999]);
  assert.equal(errorCode(run(ctx, 'd.polygon(Array.from({length: 65}, (_, i) => [i, i]));')), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'd.stroke([[1,1]]);')), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'd.graph(0,0,1,1,[[1,1]]);')), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'd.timeline(0,0,1,1,[]);')), 'invalid_argument');
});

test('invalid arguments throw invalid_argument error envelopes', () => {
  for (const bad of [
    "d.line(0,0,1,1,{tone:'red'})",
    "d.stroke([[0,0],[1,1]],{taper:'x'})",
    "d.rect(0,0,1,1,{fill:'hatch'})",
    'd.line(NaN,0,1,1)',
    "d.line('1',0,1,1)",
    "d.text(0,0,'')",
    "d.text(0,0,'a\\u0001b')",
    "d.text(0,0,'\\ud800')",
    "d.text(0,0,'x'.repeat(129))",
    "d.graph(0,0,1,1,[[0,0],[1,1]],{title:'t'.repeat(65)})",
    'd.bogus()',
    'syntax error here ((',
    "throw new Error('boom')"
  ]) {
    assert.equal(errorCode(run(ctx, bad)), 'invalid_argument', bad);
  }
  assert.equal(errorCode(run(ctx, '')), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'x'.repeat(32769))), 'invalid_argument');
});

test('budgets: 2048 marks and 16384 points, then resource_exhausted', () => {
  assert.equal(JSON.parse(run(ctx, 'for (let i = 0; i < 2048; i++) d.line(0,0,1,1);')).marks.length, 2048);
  assert.equal(errorCode(run(ctx, 'for (let i = 0; i < 2049; i++) d.line(0,0,1,1);')), 'resource_exhausted');
  const atCap = 'const p = Array.from({length: 256}, (_, i) => [i, 0]); for (let i = 0; i < 64; i++) d.stroke(p);';
  assert.equal(JSON.parse(run(ctx, atCap)).marks.length, 64);
  assert.equal(errorCode(run(ctx, atCap.replace('i < 64', 'i < 65'))), 'resource_exhausted');
  // Part budget: every ungrouped mark is its own part.
  assert.equal(errorCode(run(ctx, 'for (let i = 0; i < 3000; i++) d.line(0,0,1,1);')), 'resource_exhausted');
});

test('output is deterministic and seed-dependent; Math.random/Date.now are restored', () => {
  const src = 'const pts = d.jitter([[100,100],[900,900],[100,900]], 80); d.stroke(pts); d.line(0,0,Math.floor(Math.random()*1000),1);';
  const a = run(ctx, src);
  assert.equal(run(ctx, src), a);
  assert.notEqual(run(ctx, src, { seed: 7 }), a);
  assert.equal(run(ctx, src, { seed: 7 }), run(ctx, src, { seed: 7 }));
  // Math.random inside the script is the seeded generator, and the original is restored afterwards.
  const original = vm.runInContext('Math.random', ctx);
  run(ctx, 'd.line(0,0,1,1)');
  assert.equal(vm.runInContext('Math.random', ctx), original);
  assert.equal(JSON.parse(run(ctx, 'd.seed(3); d.text(0,0,String(d.random()))')).marks.length, 1);
});

test('options are closed: unknown keys, bad seed, bad deadline and non-JSON are rejected', () => {
  assert.equal(errorCode(vm.runInContext('__overlayRun("d.line(0,0,1,1)", "not json")', ctx)), 'invalid_argument');
  assert.equal(errorCode(vm.runInContext('__overlayRun("d.line(0,0,1,1)", "[]")', ctx)), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'd.line(0,0,1,1)', { extra: 1 })), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'd.line(0,0,1,1)', { seed: 1.5 })), 'invalid_argument');
  assert.equal(errorCode(run(ctx, 'd.line(0,0,1,1)', { deadline_ms: 0 })), 'invalid_argument');
  assert.equal(JSON.parse(run(ctx, 'd.text(0,0,String(ctx.name))', { context: { name: 'Ada' } })).marks[0].text, 'Ada');
});

test('host surface: monotonic clock budget, text metrics and drain', () => {
  let clock = 0;
  const drained = [];
  const hctx = freshContext({
    now: () => (clock += 2),
    measureText: (s, size) => s.length * size / 10,
    drain: (json) => drained.push(json)
  });
  const ok = run(hctx, "d.text(0,0,'abcd',{size:200}); d.line(0, 0, d.textWidth('abcd', 200), 1);");
  assert.equal(JSON.parse(ok).marks[1].pts[1][0], 80);
  assert.deepEqual(drained, [ok]);

  clock = 0;
  const slow = run(hctx, 'for (let i = 0; i < 100; i++) d.line(0,0,1,1);', { deadline_ms: 10 });
  assert.equal(errorCode(slow), 'deadline_exceeded');
  assert.equal(drained.length, 2);
  // Date.now follows the host clock only while a script runs.
  assert.equal(JSON.parse(run(hctx, 'd.text(0,0,typeof Date.now())')).marks[0].text, 'number');

  // Without a host the width falls back to a fixed estimate and no deadline applies.
  assert.equal(JSON.parse(run(ctx, 'd.line(0,0,d.textWidth("abcd", 200),1)')).marks[0].pts[1][0], 440);
});

test('hand-written documents survive serialize and re-validate', () => {
  const doc = JSON.parse(run(ctx, GOLDEN_SCRIPT));
  assert.equal(Draw.serialize(doc), run(ctx, GOLDEN_SCRIPT));
  doc.marks[0].extra = 1;
  assert.throws(() => Draw.serialize(doc), (e) => e.code === 'invalid_argument');
});

test('validator fuzz: random mutations only ever throw OverlayDrawError', () => {
  const base = JSON.parse(run(ctx, GOLDEN_SCRIPT));
  let seed = 12345;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff);
  const junk = [null, true, false, -1, 1.5, 10001, 'x', '', [], {}, [1], [[]], { a: 1 }, 1e9, NaN];
  function mutate(node, depth) {
    if (node === null || typeof node !== 'object' || depth > 6) return;
    const keys = Object.keys(node);
    if (!keys.length) return;
    const key = keys[Math.floor(rnd() * keys.length)];
    const roll = rnd();
    if (roll < 0.35) node[key] = junk[Math.floor(rnd() * junk.length)];
    else if (roll < 0.45) delete node[key];
    else if (roll < 0.55) node[`extra${depth}`] = 1;
    else mutate(node[key], depth + 1);
  }
  let rejected = 0;
  for (let i = 0; i < 3000; i++) {
    const copy = JSON.parse(JSON.stringify(base));
    mutate(copy, 0);
    try {
      Draw.validateDocument(copy);
    } catch (e) {
      rejected++;
      assert.equal(e.name, 'OverlayDrawError', `unexpected ${e && e.stack}`);
    }
  }
  assert.ok(rejected > 1500, `mutations should mostly be rejected (${rejected})`);
});
