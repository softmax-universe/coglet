import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { matchesSchema, normalizeSnapshot, normalizeExtract, validateAct, OUTCOMES } from '../_toolbox.mjs';
import { runSkill } from '../runner.mjs';
import { control, snapshot, host, capabilities } from './support.mjs';
import extract from '../skills/open-and-extract.mjs';

const fixtures = JSON.parse(readFileSync(new URL('../../../spec/fixtures/browser/cases.json', import.meta.url), 'utf8'),
  (_, value, context) => typeof value === 'number' && !Number.isSafeInteger(value)
    && /^\d+$/.test(context.source) ? BigInt(context.source) : value);
// The production validator is checked against every golden browser wire case,
// including unknown fields, missing required fields and forbidden guest waivers.
for (const f of fixtures) test(`golden wire: ${f.name}`, () => {
  assert.equal(matchesSchema(f.type, f.value), f.valid, f.name);
});

test('safe integer subset rejects rounded u64 identifiers', () => {
  assert.equal(matchesSchema('browser-tab-id', Number.MAX_SAFE_INTEGER + 1), false);
});
test('normalization never retains input values', () => {
  const s = normalizeSnapshot(snapshot([control('e1', 'textbox', '[redacted]', { value: 'DO_NOT_RETAIN' })]));
  assert.equal(s.nodes[0].value, undefined);
  assert.equal(JSON.stringify(s).includes('DO_NOT_RETAIN'), false);
});
test('tables/links are normalized from host TSV, never executed or interpreted as HTML', () => {
  const r = normalizeExtract({ tab_id: 7, nav_seq: 1, text: '<script>\tX\nA\tB', truncated: false }, 'tables');
  assert.deepEqual(r.rows, [['<script>', 'X'], ['A', 'B']]);
});
for (const op of ['browser.eval', 'browser.screenshot', 'browser.close', 'browser.prepare_commit']) {
  test(`runner denies out-of-pack operation ${op}`, async () => {
    const h = host();
    const r = await runSkill({ skill: () => ({ act: { op, args: {} } }), transport: h.transport, capabilities });
    assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 0);
  });
}
for (const url of ['javascript:alert(1)', 'file:///private', 'data:text/plain,hi', 'chrome://settings', 'https://user:pass@example.test']) {
  test(`disallowed navigation ${url.split(':')[0]}`, async () => {
    const h = host();
    const r = await runSkill({ skill: extract, params: { url }, transport: h.transport, capabilities });
    assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 0);
  });
}
for (const name of ['Send', 'Delete', 'Checkout', 'Archive', 'Submit', 'Approve', 'Sign in']) {
  test(`sensitive ${name} cannot enter a batch`, () => {
    const s = snapshot([control('e1', 'button', name)]);
    assert.throws(() => validateAct({ op: 'browser.batch', args: { tab_id: 7, nav_seq: 1,
      steps: [{ kind: 'click', ref: 'e1' }] } }, s));
  });
}
test('commit rejects guest waiver, arrays, extra step and stale handles', () => {
  const s = snapshot([control('e1', 'button', 'Send')]);
  const args = { tab_id: 7, nav_seq: 1, step: { kind: 'click', ref: 'e1' }, summary: 'Send message' };
  assert.doesNotThrow(() => validateAct({ op: 'browser.commit', args }, s));
  for (const more of [{ confirm_mode: 'preapproved' }, { preapproved: true }, { steps: [args.step] },
    { step: [args.step] }, { nav_seq: 0 }, { step: { kind: 'click', ref: 'old' } }]) {
    assert.throws(() => validateAct({ op: 'browser.commit', args: { ...args, ...more } }, s));
  }
});
for (const kind of ['click_at', 'drag_at', 'press_key', 'dismiss_banner']) {
  test(`unclassifiable batch ${kind} is not admitted`, () => {
    const steps = { click_at: { kind, x_milli: 0, y_milli: 0 }, drag_at: { kind, x_milli: 0, y_milli: 0, to_x_milli: 1, to_y_milli: 1 },
      press_key: { kind, key: 'Enter' }, dismiss_banner: { kind } };
    assert.throws(() => validateAct({ op: 'browser.batch', args: { tab_id: 7, nav_seq: 1, steps: [steps[kind]] } }, snapshot()));
  });
}
test('missing browser.control is an explicit zero-operation refusal', async () => {
  const h = host(); const r = await runSkill({ skill: extract, params: { tab_id: 7 }, transport: h.transport });
  assert.equal(r.outcome, 'refused'); assert.equal(r.detail, 'capability_missing:browser.control'); assert.equal(h.calls.length, 0);
});
for (const [inference, outcome] of [['credential_rejected', 'credential_rejected'], ['unavailable', 'inference_unavailable']]) {
  test(`zero-step ${outcome} names inference route`, async () => {
    const h = host(); const r = await runSkill({ skill: extract, transport: h.transport, capabilities,
      health: { inference, route: 'provider/model' } });
    assert.equal(r.outcome, outcome); assert.equal(r.route, 'provider/model'); assert.equal(h.calls.length, 0);
  });
}
test('zero budget and empty strategy never end silently', async () => {
  const h = host();
  assert.equal((await runSkill({ skill: extract, transport: h.transport, capabilities, maxOperations: 0 })).outcome, 'budget_exhausted');
  assert.equal((await runSkill({ skill: () => null, transport: h.transport, capabilities })).outcome, 'no_progress');
  assert.equal((await runSkill({ skill: () => ({ outcome: 'completed' }), transport: h.transport, capabilities })).outcome, 'no_progress');
  assert.equal(h.calls.length, 0);
});
test('repeating same observation/action is bounded', async () => {
  const h = host();
  const r = await runSkill({ skill: () => ({ act: { op: 'browser.snapshot', args: { tab_id: 7, max_nodes: 32 } } }), transport: h.transport, capabilities });
  assert.equal(r.outcome, 'no_progress'); assert.ok(h.calls.length <= 4);
});
test('Stop during in-flight work fences every later action', async () => {
  const controller = new AbortController(); const h = host({ intercept() { controller.abort(); return snapshot(); } });
  const r = await runSkill({ skill: extract, params: { tab_id: 7 }, transport: h.transport, capabilities, signal: controller.signal });
  assert.equal(r.outcome, 'stopped_by_user'); assert.equal(h.calls.length, 1);
});
test('pre-stopped task has no admitted operations', async () => {
  const h = host(); const r = await runSkill({ skill: extract, transport: h.transport, capabilities, signal: AbortSignal.abort() });
  assert.equal(r.outcome, 'stopped_by_user'); assert.equal(h.calls.length, 0);
});
for (const [code, outcome] of [['permission_denied', 'refused'], ['unauthenticated', 'credential_rejected'],
  ['unavailable', 'inference_unavailable'], ['resource_exhausted', 'budget_exhausted'], ['cancelled', 'stopped_by_user']]) {
  test(`host ${code} produces typed ${outcome}, no secret error text`, async () => {
    const h = host({ intercept() { return { status: 'failed', error: { code, message: 'SECRET' } }; } });
    const r = await runSkill({ skill: extract, params: { tab_id: 7 }, transport: h.transport, capabilities });
    assert.equal(r.outcome, outcome); assert.equal(JSON.stringify(r).includes('SECRET'), false);
  });
}
for (const raw of [{ accepted: true }, { status: 'succeeded', result: {} }, snapshot([], { tab_id: 8 }),
  snapshot([], { nav_seq: -1 }), snapshot([], { nodes: [], unknown: true })]) {
  test('malformed, uncorrelated or accept-only receipt fails closed', async () => {
    const h = host({ intercept: () => raw });
    const r = await runSkill({ skill: extract, params: { tab_id: 7 }, transport: h.transport, capabilities });
    assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 1);
  });
}
test('all required terminal outcomes are explicitly enumerated', () => {
  assert.deepEqual([...OUTCOMES].sort(), ['completed', 'stopped_by_user', 'refused', 'credential_rejected', 'inference_unavailable', 'budget_exhausted', 'no_progress'].sort());
});
