// Live-export contract parity (JS side). Drives the SAME corpus as
// tools/console/tests/test_live_corpus.py (LiveExport.snapshot) through
// consoleToSnapshot, so drift between the two hand-written validators fails a test.
// The corpus lives under tools/console/tests/; the relative path below resolves from a
// clean checkout (surfaces/observability-ui/test -> repo root). Test-only.
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { consoleToSnapshot } from '../console-adapter.mjs';

const corpus = JSON.parse(readFileSync(
  new URL('../../../tools/console/tests/live_export_corpus.json', import.meta.url), 'utf8'));
const NOW = corpus.now;

const at = (doc, path) => path.reduce((cur, seg) => cur[seg], doc);
const target = i => ({ coglet: `coglet:${i.toString(16).padStart(64, '0')}`, device: 'bb'.repeat(32), connected: true, events: [] });
const event = i => ({ source: `surface:${'d'.repeat(64)}`, target: `coglet:${'cc'.repeat(32)}`, seq: String(i), kind: 'k', correlation_id: '11'.repeat(16) });

function resolve(doc, value) {
  if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
    if ('$now' in value) return NOW + value.$now;
    if ('$targets' in value) return Array.from({ length: value.$targets }, (_, i) => target(i + 1));
    if ('$events' in value) return Array.from({ length: value.$events }, (_, i) => event(i));
    if ('$clone' in value) return structuredClone(at(doc, value.$clone));
  }
  return value;
}
function build(ops) {
  const doc = structuredClone(corpus.base);
  doc.published_at = NOW; // base's {"$now": 0} placeholder
  for (const { op, path, value } of ops) {
    const parent = at(doc, path.slice(0, -1));
    const last = path[path.length - 1];
    if (op === 'set') parent[last] = resolve(doc, value);
    else if (op === 'append') parent[last].push(resolve(doc, value));
    else if (op === 'delete') { if (Array.isArray(parent)) parent.splice(last, 1); else delete parent[last]; }
    else assert.fail(`unknown op ${op}`);
  }
  return doc;
}
const decide = (doc, nowSec = NOW) => {
  try { consoleToSnapshot(doc, { nowSec }); return 'accept'; } catch { return 'reject'; }
};

test('corpus has the expected breadth and unique names', () => {
  assert.ok(corpus.valid.length >= 8);
  assert.ok(corpus.invalid.length >= 60);
  assert.ok(corpus.known_divergence.length >= 1);
  const names = ['valid', 'invalid', 'known_divergence', 'raw'].flatMap(k => corpus[k].map(c => c.name));
  assert.equal(new Set(names).size, names.length);
});

for (const c of corpus.valid) {
  test(`live corpus valid: ${c.name}`, () => assert.equal(decide(build(c.ops)), 'accept'));
}
for (const c of corpus.invalid) {
  test(`live corpus invalid: ${c.name}`, () => assert.equal(decide(build(c.ops)), 'reject'));
}
for (const c of corpus.known_divergence) {
  test(`live corpus known divergence (pins JS side): ${c.name}`, () => {
    assert.ok(c.reason);
    assert.notEqual(c.python, c.js, 'a divergence must actually differ');
    assert.equal(decide(build(c.ops)), c.js);
  });
}
for (const c of corpus.raw) {
  test(`live corpus raw text: ${c.name}`, () => {
    assert.ok(c.reason);
    const text = c.text.replaceAll('$NOW', String(NOW));
    if (c.js === 'host_parser') {
      // Duplicate keys are refused by the host/Python reader; JSON.parse silently keeps the last.
      assert.doesNotThrow(() => JSON.parse(text));
      return;
    }
    assert.equal(decide(JSON.parse(text)), c.js);
  });
}

test('freshness window is the closed integer range now-published in [-2, 8], identical to Python', () => {
  const doc = build([]);
  for (let offset = -12; offset <= 12; offset++) {
    assert.equal(decide(doc, NOW + offset), offset >= -2 && offset <= 8 ? 'accept' : 'reject', `offset ${offset}`);
  }
  for (const c of corpus.freshness_fractional_now) {
    assert.equal(decide(doc, NOW + c.now_offset), c.expect, c.name);
  }
});
