import test from 'node:test';
import assert from 'node:assert/strict';
import { digest, TYPES } from '../_toolbox.mjs';
import { project, expand, deriveUsage, TOKENS_UNKNOWN } from '../deferral.mjs';

const names = ['get', 'list', 'update', 'archive'];
const schemaJson = name => JSON.stringify({ type: 'object', properties: { [name]: { type: 'string', description: 'x'.repeat(200) } } });
const schemas = names.map(tool => ({ server: 'app', tool, schema_json: schemaJson(tool) }));
const tools = names.map(tool => ({ server: 'app', tool, effect: tool === 'get' || tool === 'list' ? 'read' : 'write',
  approval: tool === 'get' || tool === 'list' ? 'none' : 'person', accounts: ['work'], schema_sha256: digest(schemaJson(tool)) }));
const catalog = { revision: 7n, tools };
const page = (events, extra = {}) => ({ events, ...extra });
const ev = (tool, seq) => ({ server: 'app', tool, seq });
const history = [page([ev('get', 95), ev('update', 10)])];
const deferral = { window: 50, mode: 'enforce' };
const freeze = v => { if (v && typeof v === 'object') { Object.values(v).forEach(freeze); Object.freeze(v); } return v; };
const names_ = r => JSON.parse(r.serialized).tools.map(t => [t.tool, t.deferred === true]);

test('used tool is retained and unused tools become names-only stubs after the window', () => {
  const r = project({ catalog, schemas, history, deferral });
  assert.deepEqual(names_(r), [['get', false], ['list', true], ['update', true], ['archive', true]]);
  const stub = JSON.parse(r.serialized).tools[1];
  assert.deepEqual(stub, { server: 'app', tool: 'list', deferred: true });
  assert.deepEqual(r.report.tools, { total: 4, presented: 1, deferred: 3, unverified: 0 });
});

test('no deferral until the window has elapsed; observe mode presents everything and reports candidates', () => {
  const early = project({ catalog, schemas, history: [page([ev('get', 3)])], deferral });
  assert.equal(early.report.window_elapsed, false);
  assert.equal(early.report.tools.deferred, 0);
  const observe = project({ catalog, schemas, history, deferral: { window: 50 } });
  assert.equal(observe.report.mode, 'observe');
  assert.equal(observe.report.tools.deferred, 0);
  assert.equal(observe.report.savings.bytes_saved, 0);
  assert.deepEqual(observe.report.would_defer.map(d => d.tool), ['list', 'update', 'archive']);
  assert.equal(observe.report.savings.candidate_bytes_saved,
    project({ catalog, schemas, history, deferral }).report.savings.bytes_saved);
});

test('savings are exact serialized UTF-8 bytes; tokens are explicitly unknown, never bytes', () => {
  const r = project({ catalog, schemas, history, deferral });
  const baseline = project({ catalog, schemas, history: [], deferral: { window: 1000, mode: 'enforce' } });
  const s = r.report.savings;
  assert.equal(s.unit, 'utf8_bytes');
  assert.equal(s.projected_bytes, Buffer.byteLength(r.serialized));
  assert.equal(s.baseline_bytes, Buffer.byteLength(baseline.serialized));
  assert.equal(s.bytes_saved, s.baseline_bytes - s.projected_bytes);
  assert.equal(s.bytes_saved, r.report.deferred.reduce((n, d) => n + d.bytes_saved, 0));
  assert.ok(s.bytes_saved > 600);
  assert.equal(s.tokens_saved, null);
  assert.equal(s.tokens, TOKENS_UNKNOWN);
  assert.ok(!('token_estimate' in s));
});

test('stable repeat projections and observe-mode source immutability', () => {
  const inputs = freeze(structuredClone({ catalog: { revision: 7, tools }, schemas, history }));
  const before = JSON.stringify(inputs);
  for (const mode of ['observe', 'enforce']) {
    const a = project({ ...inputs, deferral: { window: 50, mode } });
    const b = project({ ...inputs, deferral: { window: 50, mode } });
    assert.equal(a.serialized, b.serialized);
    assert.deepEqual(a.report, b.report);
  }
  assert.equal(JSON.stringify(inputs), before);
  // Catalog order and unchanged entries' bytes are the prefix, whatever the history order.
  const reversed = [page([ev('update', 10), ev('get', 95)])];
  assert.equal(project({ catalog, schemas, history: reversed, deferral }).serialized,
    project({ catalog, schemas, history, deferral }).serialized);
  const withExtra = { revision: 7n, tools: [...tools, { ...tools[0], tool: 'zzz', schema_sha256: digest('{}') }] };
  const longer = project({ catalog: withExtra, schemas: [...schemas, { server: 'app', tool: 'zzz', schema_json: '{}' }], history, deferral });
  const shorter = project({ catalog, schemas, history, deferral });
  const strip = s => s.slice(0, s.lastIndexOf(']}'));
  assert.ok(strip(longer.serialized).startsWith(strip(shorter.serialized)));
});

test('used tool gaining usage inside the window stays retained; stale usage does not', () => {
  const stale = project({ catalog, schemas, history: [page([ev('get', 10), ev('list', 95)])], deferral });
  assert.deepEqual(names_(stale).filter(([, d]) => !d).map(([t]) => t), ['list']);
  const boundary = project({ catalog, schemas, history: [page([ev('get', 50), ev('list', 100)])], deferral });
  assert.deepEqual(names_(boundary).filter(([, d]) => !d).map(([t]) => t), ['list']);
});

test('expansion materializes only the digest-verified schema from the granted catalog', () => {
  const r = expand({ catalog, schemas, server: 'app', tool: 'update', revision: 7n });
  assert.equal(r.ok, true);
  assert.equal(r.entry.schema_json, schemaJson('update'));
  assert.equal(digest(r.entry.schema_json), r.entry.schema_sha256);
  assert.equal(r.entry.effect, 'write');
  assert.equal(r.entry.approval, 'person');
  assert.deepEqual(r.entry.accounts, ['work']);
  assert.notEqual(r.entry.accounts, tools[2].accounts);
});

test('expansion refuses pin mismatch, missing and ambiguous schemas', () => {
  const tampered = schemas.map(s => s.tool === 'update' ? { ...s, schema_json: s.schema_json + ' ' } : s);
  assert.deepEqual(expand({ catalog, schemas: tampered, server: 'app', tool: 'update' }), { ok: false, reason: 'schema_pin_mismatch' });
  assert.equal(expand({ catalog, schemas: schemas.slice(0, 1), server: 'app', tool: 'update' }).reason, 'schema_missing');
  assert.equal(expand({ catalog, schemas: [...schemas, schemas[2]], server: 'app', tool: 'update' }).reason, 'schema_ambiguous');
  // A pin mismatch yields a stub and a reason in projections too, never an unverified schema.
  const r = project({ catalog, schemas: tampered, history, deferral: { window: 50 } });
  assert.deepEqual(r.report.unverified, [{ server: 'app', tool: 'update', reason: 'schema_pin_mismatch' }]);
  assert.ok(!r.serialized.includes(schemas[2].schema_json.slice(1, 60) + ' '));
  assert.deepEqual(JSON.parse(r.serialized).tools[2], { server: 'app', tool: 'update', deferred: true });
});

test('revoked, unknown, ungranted and stale-revision tools cannot materialize', () => {
  const revoked = { revision: 8n, tools: tools.filter(t => t.tool !== 'update') };
  assert.equal(expand({ catalog: revoked, schemas, server: 'app', tool: 'update' }).reason, 'unknown_tool');
  assert.equal(expand({ catalog, schemas, server: 'app', tool: 'nope' }).reason, 'unknown_tool');
  assert.equal(expand({ catalog, schemas, server: 'other', tool: 'get' }).reason, 'unknown_tool');
  assert.equal(expand({ catalog, schemas, server: 'app', tool: 'update', revision: 6n }).reason, 'catalog_changed');
  const ungranted = { revision: 7n, tools: tools.map(t => t.tool === 'update' ? { ...t, accounts: [] } : t) };
  assert.equal(expand({ catalog: ungranted, schemas, server: 'app', tool: 'update' }).reason, 'not_granted');
  assert.equal(expand({ catalog, schemas, server: '', tool: 'update' }).reason, 'invalid_request');
  const dup = { revision: 7n, tools: [...tools, tools[0]] };
  assert.equal(expand({ catalog: dup, schemas, server: 'app', tool: 'get' }).reason, 'duplicate_tool');
  // Usage history for a revoked tool never resurrects it in a projection.
  const r = project({ catalog: revoked, schemas, history: [page([ev('update', 99)])], deferral });
  assert.ok(!r.serialized.includes('"update"'));
});

test('schema charging precedes allocation: exhausted budgets refuse without presenting anything', () => {
  assert.throws(() => project({ catalog, schemas, history, deferral, catalogLimits: { bytes: 600, nodes: 262144 } }), /resource_exhausted/);
  assert.equal(expand({ catalog, schemas, server: 'app', tool: 'get', catalogLimits: { bytes: 100, nodes: 262144 } }).reason, 'resource_exhausted');
  assert.throws(() => project({ catalog, schemas, history, deferral, catalogLimits: { bytes: 1e9, nodes: 3 } }), /resource_exhausted/);
});

test('history limit, cursor chain, duplicate and malformed handling', () => {
  const many = [page(Array.from({ length: 10 }, (_, i) => ev('get', i)))];
  assert.throws(() => deriveUsage(many, { historyLimit: 10 }), /history_limit/);
  assert.equal(deriveUsage(many, { historyLimit: 11 }).stats.accepted, 10);
  assert.throws(() => project({ catalog, schemas, history: many, deferral: { ...deferral, historyLimit: 5 } }), /history_limit/);
  assert.throws(() => deriveUsage([page([], { next_cursor: 'a' })]), /history_incomplete/);
  assert.throws(() => deriveUsage([page([], { next_cursor: 'a' }), page([], { cursor: 'b' })]), /history_cursor_mismatch/);
  assert.throws(() => deriveUsage([page([], { next_cursor: 'a' }), page([], { cursor: 'a', next_cursor: 'a' })]), /history_cursor_loop/);
  assert.throws(() => deriveUsage([page([], { cursor: 'a' })]), /history_cursor_mismatch/);
  assert.throws(() => deriveUsage([page([], { next_cursor: '' })]), /history_cursor_invalid/);
  assert.throws(() => deriveUsage([page([], { next_cursor: 'x'.repeat(513) })]), /history_cursor_invalid/);
  for (const bad of [null, {}, [null], [{}], [{ events: 'x' }]]) assert.throws(() => deriveUsage(bad), /invalid_history|history_cursor_invalid/);
  // Empty pages are charged, so a long chain of empties cannot be free.
  const empties = Array.from({ length: 6 }, (_, i) => page([], { ...(i ? { cursor: `c${i}` } : {}), ...(i < 5 ? { next_cursor: `c${i + 1}` } : {}) }));
  assert.throws(() => deriveUsage(empties, { historyLimit: 5 }), /history_limit/);
  assert.equal(deriveUsage(empties, { historyLimit: 6 }).stats.pages, 6);

  const chain = deriveUsage([page([ev('get', 1), ev('get', 1), ev('list', 2)], { next_cursor: 'p2' }),
    page([ev('get', 1), ev('update', 3)], { cursor: 'p2' })]);
  assert.deepEqual(chain.stats, { accepted: 3, duplicates: 2, malformed: 0, pages: 2 });
  const malformed = deriveUsage([page([null, 'x', { server: 'app' }, ev('get', -1), ev('get', 1.5), { ...ev('get', 1), extra: 1 },
    { server: 'app', tool: 'get', seq: 2n }, { server: '', tool: 'get', seq: 1 }, ev('get', 4)])]);
  assert.deepEqual(malformed.stats, { accepted: 1, duplicates: 0, malformed: 8, pages: 1 });
  // Future events relative to an explicit clock are malformed, not trusted.
  assert.equal(deriveUsage([page([ev('get', 100)])], { now: 50 }).stats.malformed, 1);
});

test('invalid configuration and catalogs refuse; malformed history never drops a used tool', () => {
  for (const d of [undefined, {}, { window: 0 }, { window: 1.5 }, { window: 5, mode: 'auto' }, { window: 5, now: -1 }, { window: 5, historyLimit: 1e9 }]) {
    assert.throws(() => project({ catalog, schemas, history, deferral: d }), /invalid_deferral_config/);
  }
  assert.throws(() => project({ catalog: null, schemas, history, deferral }), /invalid_catalog/);
  assert.throws(() => project({ catalog: { revision: 1n, tools: [{ ...tools[0], approval: 'kernel' }] }, schemas, history, deferral }), /invalid_catalog/);
  assert.throws(() => project({ catalog: { revision: 1n, tools: [tools[0], tools[0]] }, schemas, history, deferral }), /duplicate_tool/);
  const noisy = project({ catalog, schemas, history: [page([null, ev('get', 95), { ...ev('list', 96), extra: 1 }])], deferral });
  assert.deepEqual(names_(noisy).filter(([, d]) => !d).map(([t]) => t), ['get']);
  assert.equal(noisy.report.history.malformed, 2);
});

test('deferral is presentation only: no tool or account gains authority, and the wire catalog is untouched', () => {
  const copy = structuredClone(catalog);
  const r = project({ catalog, schemas, history, deferral });
  assert.deepEqual(catalog, copy);
  const shown = JSON.parse(r.serialized).tools;
  assert.equal(shown.length, tools.length);
  assert.ok(shown.every(t => t.deferred === true || (t.accounts.length && t.approval === (t.effect === 'write' ? 'person' : 'none'))));
  assert.deepEqual(Object.keys(TYPES).sort(), ['macos.script', 'macos.step', 'mcp.call', 'mcp.catalog', 'mcp.write_call']);
});
