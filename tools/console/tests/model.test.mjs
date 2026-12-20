// Validator parity: model.js (browser) must accept/reject exactly what schema.py (server)
// does. Both are driven by tests/invalid_corpus.json; test_console.py runs the same corpus
// against schema.py. Run: node --test tools/console/tests/*.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { validate, parseTopology, presenceOf, MAX_BYTES } from '../model.js';

const load = name => JSON.parse(readFileSync(new URL(name, import.meta.url), 'utf8'));
const demo = () => load('../fixtures/demo.json');
const corpus = load('./invalid_corpus.json');

const entry = (list, id) => {
  const found = list.find(x => x.id === id);
  assert.ok(found, `corpus references unknown id ${id}`);
  return found;
};
function step(doc, seg) {
  const key = typeof seg === 'object' && seg.$repeat ? seg.$repeat[0].repeat(seg.$repeat[1]) : seg;
  return key;
}
function at(doc, path) {
  let cur = doc;
  for (const raw of path) {
    const seg = step(doc, raw);
    if (typeof seg === 'string' && /^(node|edge|region):/.test(seg)) {
      const [kind, id] = [seg.split(':', 1)[0], seg.slice(seg.indexOf(':') + 1)];
      cur = entry(kind === 'node' ? doc.nodes : kind === 'edge' ? doc.edges : doc.layout.regions, id);
    } else cur = cur[seg];
  }
  return cur;
}
function resolve(doc, value) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return value;
  if ('$repeat' in value) {
    const [item, n] = value.$repeat;
    return typeof item === 'string' ? item.repeat(n) : Array.from({ length: n }, () => item);
  }
  if ('$clone' in value) return structuredClone(at(doc, value.$clone));
  if ('$nest' in value) { let v = 0; for (let i = 0; i < value.$nest; i++) v = { n: v }; return v; }
  if ('$regions' in value) return Array.from({ length: value.$regions }, (_, i) => ({ id: `r${i}`, node: 'world', x: 0, y: 0 }));
  return value;
}
function apply(doc, ops) {
  for (const { op, path, value } of ops) {
    const parent = at(doc, path.slice(0, -1));
    const last = step(doc, path[path.length - 1]);
    if (op === 'set') parent[last] = resolve(doc, value);
    else if (op === 'append') parent[last].push(resolve(doc, value));
    else if (op === 'delete') delete parent[last];
    else assert.fail(`unknown op ${op}`);
  }
  return doc;
}

test('demo fixture validates and parses through the strict parser', () => {
  validate(demo());
  const raw = readFileSync(new URL('../fixtures/demo.json', import.meta.url), 'utf8');
  assert.equal(parseTopology(raw).root, 'world');
});

for (const c of corpus.valid) {
  test(`corpus valid: ${c.name}`, () => {
    validate(apply(demo(), c.ops));
  });
}
for (const c of corpus.invalid) {
  test(`corpus invalid: ${c.name}`, () => {
    const doc = apply(demo(), c.ops);
    assert.throws(() => validate(doc), Error);
    assert.throws(() => parseTopology(JSON.stringify(doc)), Error);
  });
}
for (const c of corpus.raw_invalid) {
  test(`corpus raw invalid: ${c.name}`, () => {
    assert.throws(() => parseTopology(c.pad ? ' '.repeat(c.pad) : c.text), Error);
  });
}

test('parseTopology rejects duplicate keys that JSON.parse would silently drop', () => {
  const dup = '{"schemaVersion":1,"schemaVersion":2}';
  assert.doesNotThrow(() => JSON.parse(dup));
  assert.throws(() => parseTopology(dup), /Duplicate JSON key/);
});

test('parseTopology enforces the byte cap in bytes, not characters', () => {
  assert.throws(() => parseTopology(' '.repeat(MAX_BYTES + 1)), /1,000,000 bytes/);
  // 3-byte characters: under the cap by length, over it by encoded size.
  assert.throws(() => parseTopology('字'.repeat(Math.floor(MAX_BYTES / 3) + 1)), /1,000,000 bytes/);
});

test('parseTopology accepts compact, reformatted and unicode documents', () => {
  const d = demo();
  d.title = '字字 · café';
  for (const raw of [JSON.stringify(d), JSON.stringify(d, null, 4), ` \n${JSON.stringify(d)}\n `]) {
    assert.equal(parseTopology(raw).title, d.title);
  }
});

test('presenceOf classifies unknown, attention, present, aggregate and absent', () => {
  const d = validate(demo());
  assert.equal(presenceOf(d, 'hub.router'), 'attention');
  assert.equal(presenceOf(d, 'mac.voice'), 'present');
  assert.equal(presenceOf(d, 'mac.avatar'), 'present');
  assert.equal(presenceOf(d, 'hub.builder'), 'absent');
  assert.equal(presenceOf(d, 'mac.io'), 'absent');
  // containers holding the attention or a present coglet aggregate it
  for (const id of ['hub.runtime', 'hub', 'mac.runtime', 'mac', 'world', 'cogent']) {
    assert.equal(presenceOf(d, id), 'aggregate', id);
  }
  // containers with no present descendants are absent
  for (const id of ['phone', 'phone.runtime', 'dog', 'home', 'factory']) {
    assert.equal(presenceOf(d, id), 'absent', id);
  }
  d.presence.known = false;
  for (const id of ['hub.router', 'mac.voice', 'world', 'phone']) assert.equal(presenceOf(d, id), 'unknown', id);
});

test('presenceOf terminates on shared logical children (assembly diamond)', () => {
  const d = validate(demo());
  d.presence.present = [];
  d.presence.attention = 'hub.builder';
  assert.equal(presenceOf(d, 'factory'), 'aggregate');
  assert.equal(presenceOf(d, 'cogent'), 'aggregate');
  assert.equal(presenceOf(d, 'hub.runtime'), 'aggregate');
  assert.equal(presenceOf(d, 'hub.router'), 'absent');
});
