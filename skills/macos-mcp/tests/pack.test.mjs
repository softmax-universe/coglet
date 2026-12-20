import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { runSkill } from '../runner.mjs';
import { skills, recall, runRequest } from '../skill-recall.mjs';
import { digest, wire, matches, supported } from '../_toolbox.mjs';
import query from '../skills/query-mcp-tool.mjs';
import write from '../skills/stage-mcp-write.mjs';
import script from '../skills/run-pinned-shortcut.mjs';
import step from '../skills/supervised-ui-step.mjs';

const schema_json = JSON.stringify({ type: 'object', properties: { id: { type: 'string', minLength: 1 } }, required: ['id'], additionalProperties: false });
const schemas = ['get', 'update'].map(tool => ({ server: 'app', tool, schema_json }));
const tools = ['get', 'update'].map(tool => ({ server: 'app', tool, effect: tool === 'get' ? 'read' : 'write', approval: tool === 'get' ? 'none' : 'person', accounts: ['work'], schema_sha256: digest(schema_json) }));
const request = tool => ({ server: 'app', tool, account: 'work', args: { id: 'item-1' } });
const policy = () => ({ complete: true, intent: 'view item', target_bundle_id: 'org.example.App', tools: [], scripts: [], otherAdapter: false });
const uiStep = { kind: 'type', target_bundle_id: 'org.example.App', description: 'Enter public search', text: 'public query' };
const template = { kind: 'applescript', target_bundle_id: 'org.example.App', template_id: 'view-item', args: ['item-1'] };
const ui = async target_bundle_id => ({ target_bundle_id, authDialog: false, secureTextField: false, systemAuth: false });
const capabilities = ['mcp.bridge', 'mcp.write', 'macos.automation', 'macos.step'];
function fixture(options = {}) {
  const calls = [];
  const transport = async action => {
    calls.push(action);
    if (options.reply) return options.reply(action, calls.length);
    if (action.op === 'mcp.catalog') return { revision: 1, tools: structuredClone(tools) };
    if (action.op === 'macos.script') return { exit_status: 0, output: 'public result', truncated: false };
    if (action.op === 'macos.step') return {};
    return { is_error: false, result_json: '{"id":"item-1"}' };
  };
  return { calls, options: { transport, capabilities, schemas, hostPolicy: policy(), inspectUI: ui, ...options } };
}
const actionSkill = action => (obs, mem) => mem.sent ? { outcome: 'completed' } : { act: action, mem: { sent: true } };

test('discover and query read tool with explicit account and digest-checked schema', async () => {
  const f = fixture();
  const r = await runSkill({ ...f.options, skill: query, params: request('get') });
  assert.equal(r.outcome, 'completed');
  assert.deepEqual(r.operations, ['mcp.catalog', 'mcp.call']);
  assert.deepEqual(f.calls[1].args, { server: 'app', tool: 'get', account: 'work', args_json: '{"id":"item-1"}' });
  assert.equal(r.results[0].receipt.result_json, '{"id":"item-1"}');
});

test('lookup then exactly one person-confirmed mutation; no consent waiver field', async () => {
  const f = fixture();
  const r = await runSkill({ ...f.options, skill: write, params: { lookup: request('get'), write: { ...request('update'), summary: 'Update item-1' } } });
  assert.equal(r.outcome, 'completed');
  assert.deepEqual(r.operations, ['mcp.catalog', 'mcp.call', 'mcp.write_call']);
  assert.deepEqual(Object.keys(f.calls[2].args).sort(), ['account', 'args_json', 'server', 'summary', 'tool']);
});

for (const [name, change] of [
  ['missing account', p => { delete p.account; }],
  ['wrong account', p => { p.account = 'personal'; }],
  ['unknown tool', p => { p.tool = 'hidden'; }],
  ['write through read path', p => { p.tool = 'update'; }],
  ['extra tool arg', p => { p.args.extra = 'no'; }],
  ['missing required arg', p => { p.args = {}; }],
  ['bad type', p => { p.args.id = 42; }],
  ['secret key', p => { p.args.password = 'never-send'; }],
  ['bearer in public field', p => { p.args.id = 'Bearer never-send'; }],
]) test(`refuse ${name} before invocation`, async () => {
  const f = fixture(), params = request('get'); change(params);
  const r = await runSkill({ ...f.options, skill: query, params });
  assert.equal(r.outcome, 'refused');
  assert.deepEqual(r.operations, ['mcp.catalog']);
  assert.ok(!JSON.stringify(r).includes('never-send'));
});

test('runner fences a custom strategy even when it bypasses supplied strategies', async () => {
  for (const args of [
    { server: 'app', tool: 'update', account: 'work', args_json: '{"id":"x"}' },
    { server: 'app', tool: 'get', account: 'work', args_json: '{"id":"x"}', confirm_mode: 'preapproved' },
  ]) {
    const f = fixture();
    assert.equal((await runSkill({ ...f.options, skill: actionSkill({ op: 'mcp.call', args }) })).outcome, 'refused');
    assert.equal(f.calls.length, 1);
  }
});

test('write requires successful read on same server/account, summary, and write grant', async () => {
  const args = { server: 'app', tool: 'update', account: 'work', args_json: '{"id":"x"}', summary: 'Update x' };
  const f = fixture();
  assert.equal((await runSkill({ ...f.options, skill: actionSkill({ op: 'mcp.write_call', args }) })).detail, 'read_before_write_required');
  for (const variant of ['grant', 'summary', 'lookup']) {
    const g = fixture(), params = { lookup: request('get'), write: { ...request('update'), summary: 'Update' } };
    if (variant === 'grant') g.options.capabilities = ['mcp.bridge'];
    if (variant === 'summary') delete params.write.summary;
    if (variant === 'lookup') params.lookup.account = 'other';
    assert.equal((await runSkill({ ...g.options, skill: write, params })).outcome, 'refused');
    assert.ok(!g.calls.some(c => c.op === 'mcp.write_call'));
  }
});

test('schema bytes must match observed manifest; unknown schema keywords fail closed', async () => {
  for (const schema of [schema_json + ' ', JSON.stringify({ type: 'object', properties: { unused: { type: 'string', format: 'uri' } } })]) {
    const f = fixture(); f.options.schemas = [{ server: 'app', tool: 'get', schema_json: schema }];
    if (schema !== schema_json + ' ') f.options.reply = undefined;
    const r = await runSkill({ ...f.options, skill: query, params: request('get') });
    assert.equal(r.outcome, 'refused'); assert.equal(f.calls.length, 1);
  }
  const unsupported = JSON.stringify({ type: 'object', unevaluatedProperties: false });
  const f = fixture({ reply: () => ({ revision: 1, tools: [{ ...tools[0], schema_sha256: digest(unsupported) }] }) });
  f.options.schemas = [{ server: 'app', tool: 'get', schema_json: unsupported }];
  assert.equal((await runSkill({ ...f.options, skill: query, params: request('get') })).detail, 'invalid_tool_args');
});

test('pagination consumes every page at one revision and permits tools only after discovery', async () => {
  const f = fixture({ reply: a => a.op === 'mcp.catalog'
    ? a.args.cursor ? { revision: 8n, tools: [tools[0]] } : { revision: 8n, tools: [tools[1]], next_cursor: 'next' }
    : { is_error: false, result_json: '{}' } });
  const r = await runSkill({ ...f.options, skill: query, params: request('get') });
  assert.equal(r.outcome, 'completed'); assert.equal(f.calls[1].args.cursor, 'next');
});
for (const [name, reply] of [
  ['revision change', (a, n) => ({ revision: n, tools: [], next_cursor: 'n' })],
  ['cursor loop', () => ({ revision: 1, tools: [], next_cursor: 'n' })],
  ['duplicate tools', () => ({ revision: 1, tools: [tools[0], tools[0]] })],
  ['unreviewed approval', () => ({ revision: 1, tools: [{ ...tools[0], approval: 'kernel' }] })],
  ['unsafe classification', () => ({ revision: 1, tools: [{ ...tools[0], approval: 'person' }] })],
]) test(`catalog ${name} blocks all effects`, async () => {
  const f = fixture({ reply });
  assert.equal((await runSkill({ ...f.options, skill: step, params: uiStep })).outcome, 'refused');
  assert.ok(f.calls.every(c => c.op === 'mcp.catalog'));
});

test('pinned AppleScript template fallback works; raw code, wrong target and unpinned text refuse', async () => {
  const p = policy(); p.scripts = [{ ...template, sha256: 'a'.repeat(64) }];
  const f = fixture({ hostPolicy: p });
  assert.equal((await runSkill({ ...f.options, skill: script, params: template })).outcome, 'completed');
  for (const params of [{ ...template, script: 'tell application "System Events"' }, { ...template, template_id: 'unknown' }, { ...template, target_bundle_id: 'com.apple.systemevents' }]) {
    const g = fixture({ hostPolicy: p });
    assert.equal((await runSkill({ ...g.options, skill: script, params })).outcome, 'refused');
    assert.equal(g.calls.length, 1);
  }
});

test('S5b Shortcuts are explicitly deferred despite an enrolled name, never downgraded to UI', async () => {
  const params = { kind: 'shortcut', shortcut_name: 'Reviewed name' }, p = policy();
  p.scripts = [{ ...params, sha256: 'a'.repeat(64) }];
  const f = fixture({ hostPolicy: p });
  assert.equal((await runSkill({ ...f.options, skill: script, params })).detail, 'shortcuts_deferred');
  assert.equal((await runSkill({ ...f.options, skill: step, params: uiStep })).detail, 'prefer_allowlisted_script');
});

for (const layer of ['script', 'step']) test(`${layer} cannot bypass typed routes or missing route evidence`, async () => {
  for (const update of [p => { p.tools = [{ server: 'app', tool: 'get' }]; }, p => { p.otherAdapter = true; }, p => { p.complete = false; }, p => { p.target_bundle_id = 'com.softmax.dev'; }]) {
    const p = policy(); update(p);
    const f = fixture({ hostPolicy: p });
    const r = await runSkill({ ...f.options, skill: layer === 'script' ? script : step, params: layer === 'script' ? template : uiStep });
    assert.equal(r.outcome, 'refused'); assert.equal(f.calls.length, 1);
  }
});

test('one supervised UI effect with no confirmation waiver; host owns per-step consent', async () => {
  const f = fixture();
  const r = await runSkill({ ...f.options, skill: step, params: uiStep });
  assert.equal(r.outcome, 'completed'); assert.deepEqual(r.operations, ['mcp.catalog', 'macos.step']);
  assert.deepEqual(f.calls[1].args, uiStep);
});
for (const update of [u => { u.authDialog = true; }, u => { u.systemAuth = true; }, u => { u.secureTextField = true; }, u => { delete u.authDialog; }, u => { u.label = 'Keychain access'; }, u => { u.target_bundle_id = 'other'; }]) test('auth/unknown/mismatched UI refuses before synthesis', async () => {
  const f = fixture({ inspectUI: async id => { const u = await ui(id); update(u); return u; } });
  assert.equal((await runSkill({ ...f.options, skill: step, params: uiStep })).outcome, 'refused');
  assert.equal(f.calls.length, 1);
});

for (const reply of [
  { stopped_by_user: true }, { escape_pressed: true },
  { status: 'succeeded', result: {}, escape_pressed: true },
  { kind: 'action.outcome', payload: { status: 'succeeded', result: {}, stopped_by_user: true } },
  { status: 'cancelled', error: { code: 'cancelled' } },
  { kind: 'macos.interrupted', payload: { action_id: 'a'.repeat(32), reason: 'user_escape' } },
  { kind: 'action.outcome', payload: { status: 'failed', error: { code: 'escape_pressed' } } },
]) test('Escape/Stop halts without retry or false success', async () => {
  const f = fixture({ reply: a => a.op === 'mcp.catalog' ? { revision: 1, tools: [] } : reply });
  const r = await runSkill({ ...f.options, skill: step, params: uiStep });
  assert.equal(r.outcome, 'stopped_by_user'); assert.equal(f.calls.length, 2);
});

test('AbortSignal after dispatch and during UI inspection prevents subsequent actions', async () => {
  const controller = new AbortController();
  const f = fixture({ signal: controller.signal, inspectUI: async id => { controller.abort(); return ui(id); } });
  assert.equal((await runSkill({ ...f.options, skill: step, params: uiStep })).outcome, 'stopped_by_user');
  assert.equal(f.calls.length, 1);
  const c = new AbortController();
  const g = fixture({ signal: c.signal, reply: () => { c.abort(); return { revision: 1, tools: [] }; } });
  assert.equal((await runSkill({ ...g.options, skill: step, params: uiStep })).outcome, 'stopped_by_user');
  assert.equal(g.calls.length, 1);
});

for (const reply of [{ status: 'accepted' }, { is_error: true, result_json: 'private error' }, { status: 'failed', error: { code: 'permission_denied', message: 'private error' } }, { result_json: '{}' }]) test('failed, accepted-only or malformed call result cannot become success or retry', async () => {
  const f = fixture({ reply: a => a.op === 'mcp.catalog' ? { revision: 1, tools } : reply });
  const r = await runSkill({ ...f.options, skill: write, params: { lookup: request('get'), write: { ...request('update'), summary: 'Update' } } });
  assert.equal(r.outcome, 'refused'); assert.equal(f.calls.length, 2);
  assert.ok(!JSON.stringify(r).includes('private error'));
});

test('final action.outcome success envelope supported', async () => {
  const f = fixture({ reply: a => ({ kind: 'action.outcome', payload: { status: 'succeeded', result: a.op === 'mcp.catalog' ? { revision: 1, tools } : { is_error: false, result_json: '{}' } } }) });
  assert.equal((await runSkill({ ...f.options, skill: query, params: request('get') })).outcome, 'completed');
});

test('bounded operations and one-effect fence apply to custom looping strategies', async () => {
  const f = fixture();
  const r = await runSkill({ ...f.options, maxOperations: 3, skill: () => ({ act: { op: 'mcp.call', args: { server: 'app', tool: 'get', account: 'work', args_json: '{"id":"x"}' } } }) });
  assert.equal(r.outcome, 'budget_exhausted'); assert.equal(f.calls.length, 3);
  const g = fixture();
  const s = await runSkill({ ...g.options, skill: () => ({ act: { op: 'macos.step', args: uiStep } }) });
  assert.equal(s.detail, 'single_effect_only'); assert.equal(g.calls.length, 2);
  assert.equal((await runSkill({ ...f.options, maxOperations: 0, skill: query })).outcome, 'budget_exhausted');
});

test('read/write/script/step grants default deny; forged completion is not work', async () => {
  const f = fixture();
  assert.equal((await runSkill({ ...f.options, capabilities: [], skill: query })).detail, 'capability_missing');
  assert.equal((await runSkill({ ...f.options, skill: () => ({ outcome: 'completed' }) })).outcome, 'no_progress');
});

test('UTF-8 byte limit, float-free wire and full u64 boundaries', async () => {
  assert.ok(wire('mcp-catalog-result', { revision: 18446744073709551615n, tools: [] }));
  assert.ok(!wire('mcp-catalog-result', { revision: 18446744073709551615, tools: [] }));
  assert.ok(!wire('macos-step-args', { ...uiStep, confirm_mode: 'session' }));
  assert.ok(!wire('macos-step-args', { kind: 'click', target_bundle_id: 'org.example.App', description: 'Click', display_id: 0, x_milli: 0.5, y_milli: 0 }));
  assert.ok(!matches({ type: 'string', pattern: '^a$' }, 'b'));
  const largeSchema = JSON.stringify({ type: 'object', properties: { id: { type: 'string' } }, additionalProperties: false });
  const f = fixture({ reply: () => ({ revision: 1, tools: [{ ...tools[0], schema_sha256: digest(largeSchema) }] }), schemas: [{ server: 'app', tool: 'get', schema_json: largeSchema }] });
  assert.equal((await runSkill({ ...f.options, skill: query, params: { ...request('get'), args: { id: 'é'.repeat(40000) } } })).detail, 'invalid_tool_args');
});

test('absent-type constraints and composition still validate by instance kind', async () => {
  const constrained = { properties: { id: { minLength: 5, pattern: '^safe-' } }, required: ['id'], additionalProperties: false };
  for (const schema of [constrained, { allOf: [{ type: 'object' }, constrained] },
    { $defs: { target: constrained }, $ref: '#/$defs/target' }]) {
    assert.ok(matches(schema, { id: 'safe-id' }));
    for (const value of [{}, { id: 'x' }, { id: 'safe-id', extra: true }]) assert.ok(!matches(schema, value));
  }
  const array = { minItems: 1, maxItems: 2, items: { minLength: 3 } };
  assert.ok(matches(array, ['abc']));
  for (const value of [[], ['x'], ['abc', 'def', 'ghi']]) assert.ok(!matches(array, value));
  assert.ok(matches({ minLength: 100 }, 42)); // Inapplicable keyword is not a type assertion.
  const schema_json = JSON.stringify(constrained);
  const f = fixture({ schemas: [{ server: 'app', tool: 'get', schema_json }],
    reply: () => ({ revision: 1, tools: [{ ...tools[0], schema_sha256: digest(schema_json) }] }) });
  const r = await runSkill({ ...f.options, skill: query, params: { ...request('get'), args: {} } });
  assert.equal(r.detail, 'invalid_tool_args'); assert.equal(f.calls.length, 1);
});

test('boolean schemas, including items:false, never silently drop a constraint', async () => {
  for (const s of [false, { items: false }, { type: 'array', items: false }, { allOf: [true, { items: false }] }]) {
    assert.ok(supported(s));
    assert.ok(!matches(s, ['forbidden']));
    if (s !== false) assert.ok(matches(s, []));
  }
  assert.ok(matches({ items: true }, ['allowed']));
  assert.ok(!matches({ properties: { id: false } }, { id: 'forbidden' }));
  const schema_json = JSON.stringify({ type: 'object', properties: { ids: { type: 'array', items: false } }, required: ['ids'], additionalProperties: false });
  const f = fixture({ schemas: [{ server: 'app', tool: 'get', schema_json }],
    reply: () => ({ revision: 1, tools: [{ ...tools[0], schema_sha256: digest(schema_json) }] }) });
  const r = await runSkill({ ...f.options, skill: query, params: { ...request('get'), args: { ids: ['forbidden'] } } });
  assert.equal(r.detail, 'invalid_tool_args'); assert.equal(f.calls.length, 1);
});

test('const and enum use JSON equality, including object order under oneOf', async () => {
  const a = { a: 1, b: [2, { x: 3, y: 4 }] }, b = { b: [2, { y: 4, x: 3 }], a: 1 };
  assert.ok(matches({ const: a }, b));
  assert.ok(matches({ enum: [a] }, b));
  assert.ok(!matches({ oneOf: [{ const: a }, { const: b }] }, a));
  assert.ok(!matches({ oneOf: [{ enum: [a] }, { enum: [b] }] }, b));
  assert.ok(!matches({ oneOf: [{ const: 0 }, { const: -0 }] }, 0));
  const schema_json = JSON.stringify({ type: 'object', properties: { choice: { oneOf: [{ const: a }, { const: b }] } }, required: ['choice'] });
  const f = fixture({ schemas: [{ server: 'app', tool: 'get', schema_json }],
    reply: () => ({ revision: 1, tools: [{ ...tools[0], schema_sha256: digest(schema_json) }] }) });
  const r = await runSkill({ ...f.options, skill: query, params: { ...request('get'), args: { choice: a } } });
  assert.equal(r.detail, 'invalid_tool_args'); assert.equal(f.calls.length, 1);
});

test('full u64 display identifiers pass the runner without JSON rounding', async () => {
  const f = fixture();
  const params = { kind: 'click', target_bundle_id: 'org.example.App', description: 'Click public control', display_id: 18446744073709551615n, x_milli: 0, y_milli: 10000 };
  assert.equal((await runSkill({ ...f.options, skill: step, params })).outcome, 'completed');
  assert.equal(f.calls[1].args.display_id, 18446744073709551615n);
});

test('recall phrases match source declarations; exact whole phrase only, params separate', async () => {
  for (const s of skills) {
    const source = await readFile(new URL(`../skills/${s.name}.mjs`, import.meta.url), 'utf8');
    assert.deepEqual(source.match(/\/\/ phrases: (.*)/)[1].split(' | '), [...s.phrases]);
    for (const phrase of s.phrases) assert.equal(recall(` ${phrase.toUpperCase()} `).name, s.name);
  }
  for (const text of ['do not stage mcp write', 'stage mcp write without confirmation', 'query mcp tool update', '', null]) assert.equal(recall(text), null);
  const f = fixture();
  assert.equal((await runRequest('query mcp tool', { ...f.options, params: request('get') })).outcome, 'completed');
  assert.equal((await runRequest('unknown', f.options)).outcome, 'refused');
});
