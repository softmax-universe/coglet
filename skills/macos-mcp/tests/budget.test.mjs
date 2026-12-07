import test from 'node:test';
import assert from 'node:assert/strict';
import { CatalogBudget, Work, matches, supported, digest } from '../_toolbox.mjs';
import { runSkill } from '../runner.mjs';
import query from '../skills/query-mcp-tool.mjs';

function cost(value, options) {
  const b = new CatalogBudget();
  const before = { bytes: b.bytes, nodes: b.nodes };
  b.reserve(value, options);
  return { bytes: before.bytes - b.bytes, nodes: before.nodes - b.nodes };
}
const idle = () => ({ outcome: 'completed' });
const ref = name => ({ $ref: `#/$defs/${name}` });
function diamond(kind, levels = 14) {
  const $defs = { leaf: { const: 0 } };
  for (let i = 0; i < levels; i++) {
    const target = i ? `n${i - 1}` : 'leaf';
    $defs[`n${i}`] = { [kind]: [ref(target), ref(target)] };
  }
  return { $defs, ...ref(`n${levels - 1}`) };
}

test('CatalogBudget exact byte/node boundaries and transactional failure', () => {
  const value = { tools: [{ name: '😀é', path: 'a/b' }], revision: 1n };
  const options = { cursor: 'next', projectedNodes: 2 };
  const needed = cost(value, options);
  const exact = new CatalogBudget(needed);
  exact.reserve(value, options);
  assert.deepEqual({ bytes: exact.bytes, nodes: exact.nodes }, { bytes: 0, nodes: 0 });
  for (const key of ['bytes', 'nodes']) {
    const limits = { ...needed, [key]: needed[key] - 1 };
    const b = new CatalogBudget(limits);
    assert.throws(() => b.reserve(value, options), /resource_exhausted/);
    assert.deepEqual({ bytes: b.bytes, nodes: b.nodes }, limits);
    b.reserve(null); // A failed larger reservation did not consume allowance.
  }
});

test('decoded structure, keys, array capacity, strings and projected nodes are charged', () => {
  // UTF-16 storage dominates both ASCII and two-byte UTF-8 characters;
  // three-byte UTF-8 characters must reserve their larger encoding capacity.
  assert.equal(cost({ a: 'é' }).bytes, cost({ a: 'a' }).bytes);
  assert.ok(cost({ a: '漢' }).bytes > cost({ a: 'a' }).bytes);
  assert.ok(cost({ longerKey: '' }).bytes > cost({ a: '' }).bytes);
  assert.ok(cost([null]).bytes > cost([]).bytes);
  assert.equal(cost({}, { projectedNodes: 4 }).nodes - cost({}).nodes, 4);
  const b = new CatalogBudget({ bytes: 100000, nodes: 4 });
  assert.throws(() => b.reserve([], { projectedNodes: 4 }), /resource_exhausted/);
  assert.equal(b.nodes, 4);
});

test('cyclic/deep decoded pages refuse without stack overflow or budget mutation', () => {
  const cycle = {}; cycle.self = cycle;
  let deep = {};
  for (let i = 0; i < 1000; i++) deep = { child: deep };
  for (const value of [cycle, deep]) {
    const b = new CatalogBudget();
    assert.throws(() => b.reserve(value), /resource_exhausted/);
    assert.equal(b.nodes, 262144);
  }
});

test('oversized catalog is refused before validation, clone, strategy or effect', async () => {
  let touched = false, ran = false;
  const page = { revision: 1, tools: [], excess: 'x'.repeat(2000) };
  Object.defineProperty(page, 'mustNotRead', { enumerable: true, get() { touched = true; throw Error('clone reached'); } });
  const result = await runSkill({ skill: () => { ran = true; return idle(); },
    transport: async () => page, capabilities: ['mcp.bridge'], catalogLimits: { bytes: 1024 } });
  assert.equal(result.detail, 'resource_exhausted');
  assert.equal(result.outcome, 'refused');
  assert.deepEqual(result.operations, ['mcp.catalog']);
  assert.deepEqual(result.results, []);
  assert.equal(touched, false);
  assert.equal(ran, false);
});

test('unique cursors retained across empty pages exhaust before maxOperations', async () => {
  const pages = Array.from({ length: 10 }, (_, i) => ({ revision: 7, tools: [], next_cursor: `page-${i}` }));
  const empty = cost([]);
  const withCursor = cost(pages[0], { cursor: pages[0].next_cursor, projectedNodes: 0 });
  const withoutCursor = cost(pages[0]);
  assert.ok(withCursor.bytes > withoutCursor.bytes);
  assert.ok(withCursor.nodes > withoutCursor.nodes);
  // Enough for three pages if Set retention were forgotten, but only two when
  // both page and retained cursor storage are charged.
  for (const key of ['bytes', 'nodes']) {
    let calls = 0, ran = false;
    const result = await runSkill({ skill: () => { ran = true; return idle(); }, capabilities: ['mcp.bridge'],
      catalogLimits: { [key]: empty[key] + withoutCursor[key] * 3 },
      transport: async action => {
        assert.equal(action.args.cursor, calls ? `page-${calls - 1}` : undefined);
        return pages[calls++];
      } });
    assert.equal(result.detail, 'resource_exhausted');
    assert.equal(calls, 3);
    assert.equal(ran, false);
  }
});

test('terminal pages do not retain an undefined cursor and exact catalog budget succeeds', async () => {
  const page = { revision: 1, tools: [] };
  const total = cost(page), initial = cost([]);
  const result = await runSkill({ skill: idle, transport: async () => page, capabilities: ['mcp.bridge'],
    catalogLimits: { bytes: total.bytes + initial.bytes, nodes: total.nodes + initial.nodes } });
  assert.equal(result.outcome, 'no_progress');
});

test('Work exact boundaries include booleans, dereferences, branches and enum equality', () => {
  for (const [schema, needed] of [[true, 1], [{ allOf: [true] }, 3],
    [{ $defs: { a: true }, ...ref('a') }, 3], [{ enum: [0] }, 3]]) {
    const exact = new Work({ steps: needed });
    assert.equal(matches(schema, 0, schema, 0, exact), true);
    assert.equal(exact.remaining, 0);
    const short = new Work({ steps: needed - 1 });
    assert.equal(matches(schema, 0, schema, 0, short), false);
    assert.equal(short.exhausted, true);
  }
});

for (const kind of ['allOf', 'anyOf', 'oneOf']) {
  test(`${kind} diamond refs consume shared fuel, not fresh fuel per branch`, () => {
    const schema = diamond(kind);
    // allOf evaluates both successful arms; anyOf/oneOf must explore failures.
    const value = kind === 'allOf' ? 0 : 1;
    const work = new Work();
    assert.equal(matches(schema, value, schema, 0, work), false);
    assert.equal(work.exhausted, true);
    assert.equal(work.remaining, 0);
    const inspect = new Work();
    assert.equal(supported(schema, 0, inspect), false);
    assert.equal(inspect.exhausted, true);
  });
}

test('cyclic refs and depth overflow cannot be hidden by successful anyOf/oneOf arms', () => {
  const cycle = { $defs: { loop: ref('loop') }, anyOf: [ref('loop'), true] };
  for (const kind of ['anyOf', 'oneOf']) {
    const schema = { ...cycle, anyOf: undefined, [kind]: [ref('loop'), true] };
    delete schema.anyOf;
    schema[kind] = [ref('loop'), true];
    const work = new Work();
    assert.equal(matches(schema, 0, schema, 0, work), false);
    assert.equal(work.exhausted, true);
    assert.equal(supported(schema), false);
    assert.equal(matches(true, 0, true, 0, work), false); // sticky exhaustion
  }
  let schema = true;
  for (let i = 0; i < 65; i++) schema = { allOf: [schema] };
  assert.equal(supported(schema), false);
  assert.equal(matches(schema, 0), false);
});

test('small shared refs remain valid and support/match share a single allowance', () => {
  const schema = diamond('allOf', 2);
  assert.equal(supported(schema), true);
  assert.equal(matches(schema, 0), true);
  const work = new Work({ steps: 1 });
  assert.equal(supported(true, 0, work), true);
  assert.equal(matches(true, 0, true, 0, work), false);
});

test('runner refuses pinned cyclic/diamond schemas before invocation; raw byte pins stay authoritative', async () => {
  for (const schema of [diamond('allOf'), { $defs: { loop: ref('loop') }, ...ref('loop') }, { type: 'object' }]) {
    const schema_json = JSON.stringify(schema);
    for (const tamper of [false, true]) {
      const calls = [];
      const result = await runSkill({ skill: query, params: { server: 'app', tool: 'get', account: 'work', args: {} },
        schemas: [{ server: 'app', tool: 'get', schema_json: schema_json + (tamper ? ' ' : '') }],
        capabilities: ['mcp.bridge'], transport: async action => {
          calls.push(action.op);
          return action.op === 'mcp.catalog' ? { revision: 1, tools: [{ server: 'app', tool: 'get', accounts: ['work'],
            effect: 'read', approval: 'none', schema_sha256: digest(schema_json) }] } : { is_error: false, result_json: '{}' };
        } });
      if (tamper) assert.equal(result.detail, 'schema_pin_mismatch');
      else if (schema.$defs) assert.equal(result.detail, 'resource_exhausted');
      else assert.equal(result.outcome, 'completed');
      assert.equal(calls.includes('mcp.call'), !tamper && !schema.$defs);
    }
  }
});
