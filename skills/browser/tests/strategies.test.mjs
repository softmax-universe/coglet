import test from 'node:test';
import assert from 'node:assert/strict';
import { runSkill } from '../runner.mjs';
import extract from '../skills/open-and-extract.mjs';
import fill from '../skills/fill-form-safely.mjs';
import triage from '../skills/triage-list-and-commit.mjs';
import compare from '../skills/compare-tabs-table.mjs';
import recover from '../skills/recover-barrier-or-dialog.mjs';
import { control, snapshot, host, capabilities } from './support.mjs';

const run = (skill, params, h, options = {}) => runSkill({ skill, params, transport: h.transport, capabilities, ...options });
const ops = h => h.calls.map(c => c.op);
for (const mode of ['article', 'tables', 'links', 'text']) test(`open -> snapshot -> structured ${mode} extract -> retain result`, async () => {
  const h = host({ envelope: true });
  const r = await run(extract, { url: 'https://example.test/', mode }, h);
  assert.equal(r.outcome, 'completed');
  assert.deepEqual(ops(h), ['browser.open', 'browser.snapshot', 'browser.extract', 'browser.keep']);
  assert.equal(h.calls[0].args.task_label, 'Browser task'); assert.equal(h.calls.at(-1).args.why, 'result');
  assert.equal(r.results[0].mode, mode === 'text' ? 'article' : mode);
});
test('optional result retention may be disabled', async () => {
  const h = host(); assert.equal((await run(extract, { tab_id: 7, keep: false }, h)).outcome, 'completed');
  assert.deepEqual(ops(h), ['browser.snapshot', 'browser.extract']);
});
test('bounded pagination navigates by named control and refreshes refs', async () => {
  let page = 1;
  const nodes = [control('e1', 'link', 'Next')];
  const h = host({ nodes, intercept(a) {
    if (a.op === 'browser.batch') { page++; return { tab_id: 7, nav_seq: page, completed: 1,
      stop: 'navigated', snapshot: snapshot(nodes, { nav_seq: page }) }; }
    if (a.op === 'browser.snapshot') return snapshot(nodes, { nav_seq: page });
    if (a.op === 'browser.extract') return { tab_id: 7, nav_seq: page, text: `Page ${page}`, truncated: false };
  } });
  const r = await run(extract, { tab_id: 7, nextLabel: 'Next', maxPages: 3 }, h);
  assert.equal(r.outcome, 'completed'); assert.equal(r.results.length, 3);
  assert.deepEqual(r.results.map(r => r.text), ['Page 1', 'Page 2', 'Page 3']);
  assert.equal(h.calls.filter(c => c.op === 'browser.batch').length, 2);
});
test('truncated extraction is visible, retained and not reported complete', async () => {
  const h = host({ intercept(a) { if (a.op === 'browser.extract') return { tab_id: 7, nav_seq: 1, text: 'partial', truncated: true }; } });
  const r = await run(extract, { tab_id: 7 }, h);
  assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'extraction_truncated'); assert.equal(h.calls.at(-1).args.why, 'waiting');
});
for (const name of ['[redacted]', 'Password', 'one-time-code', 'cc-number', 'Passkey', 'Verification code']) {
  for (const skill of [extract, fill, triage, compare]) test(`${skill.name}: ${name} immediately hands off without extracting or filling`, async () => {
    const h = host({ nodes: [control('secret', 'textbox', name, { value: 'NEVER_RETAIN' })] });
    const r = await run(skill, { tab_id: 7, urls: ['https://a.test/', 'https://b.test/'], fields: [{ name: 'Email', value: 'public' }], match: 'Row', action: 'Archive' }, h);
    assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'credential_handoff');
    assert.deepEqual(ops(h).slice(-1), ['browser.keep']); assert.equal(h.calls.at(-1).args.why, 'waiting');
    assert.equal(h.calls.some(c => ['browser.extract', 'browser.batch', 'browser.commit'].includes(c.op)), false);
    assert.equal(JSON.stringify(r).includes('NEVER_RETAIN'), false);
  });
}
test('credential handoff gets safety keep even at the operation budget', async () => {
  const h = host({ nodes: [control('s', 'textbox', '[redacted]')] });
  const r = await run(extract, { tab_id: 7 }, h, { maxOperations: 1 });
  assert.equal(r.prompt.type, 'credential_handoff'); assert.equal(r.retained, true); assert.equal(h.calls.length, 2);
});
test('failed credential retention remains explicit', async () => {
  const h = host({ nodes: [control('s', 'textbox', '[redacted]')], intercept(a) {
    if (a.op === 'browser.keep') return { error: { code: 'permission_denied' } };
  } });
  const r = await run(extract, { tab_id: 7 }, h);
  assert.equal(r.outcome, 'refused'); assert.equal(r.retained, false); assert.equal(r.prompt.type, 'credential_handoff');
});
test('safe form uses type/select batch then isolated native-confirmed commit', async () => {
  const h = host({ nodes: [control('name', 'textbox', 'Name'), control('city', 'combobox', 'City'),
    control('send', 'button', 'Send')] });
  const r = await run(fill, { tab_id: 7, fields: [{ name: 'Name', value: 'Ada' }, { name: 'City', value: 'Paris' }], submit: 'Send' }, h);
  assert.equal(r.outcome, 'completed');
  assert.deepEqual(ops(h), ['browser.snapshot', 'browser.batch', 'browser.snapshot', 'browser.commit', 'browser.keep']);
  assert.deepEqual(h.calls[1].args.steps.map(s => s.kind), ['type', 'select']);
  assert.equal(h.calls[3].args.step.ref, 'send'); assert.equal('confirm_mode' in h.calls[3].args, false);
});
test('sensitive field parameters stop all filling before first batch', async () => {
  const h = host({ nodes: [control('name', 'textbox', 'Name')] });
  const r = await run(fill, { tab_id: 7, fields: [{ name: 'Name', value: 'Ada' }, { name: 'Password', value: 'SECRET' }] }, h);
  assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'credential_handoff'); assert.equal(h.calls.some(c => c.op === 'browser.batch'), false);
  assert.equal(JSON.stringify(r).includes('SECRET'), false);
});
test('duplicate/missing controls are refused, never guessed', async () => {
  for (const nodes of [[], [control('a', 'textbox', 'Name'), control('b', 'textbox', 'Name')]]) {
    const h = host({ nodes }); const r = await run(fill, { tab_id: 7, fields: [{ name: 'Name', value: 'Ada' }] }, h);
    assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 1);
  }
});
test('over-20-field form chunks bounded batches and stages without submit', async () => {
  const fields = Array.from({ length: 21 }, (_, i) => ({ name: `Field ${i}`, value: `Value ${i}` }));
  const h = host({ nodes: fields.map((f, i) => control(`e${i}`, 'textbox', f.name)) });
  const r = await run(fill, { tab_id: 7, fields }, h);
  assert.equal(r.outcome, 'completed'); assert.deepEqual(h.calls.filter(c => c.op === 'browser.batch').map(c => c.args.steps.length), [20, 1]);
  assert.equal(h.calls.some(c => c.op === 'browser.commit'), false);
});
test('missing sensitive grant refuses final action without committing', async () => {
  const h = host({ nodes: [control('name', 'textbox', 'Name'), control('send', 'button', 'Send')] });
  const r = await run(fill, { tab_id: 7, fields: [{ name: 'Name', value: 'Ada' }], submit: 'Send' }, h, { capabilities: ['browser.control'] });
  assert.equal(r.outcome, 'refused'); assert.equal(r.detail, 'capability_missing:browser.sensitive'); assert.equal(h.calls.some(c => c.op === 'browser.commit'), false);
});
for (const stop of ['error', 'dialog', 'navigated', 'permission_denied']) test(`form partial batch ${stop} never replays or submits`, async () => {
  const nodes = [control('name', 'textbox', 'Name'), control('city', 'textbox', 'City'), control('send', 'button', 'Send')];
  const h = host({ nodes, intercept(a) {
    if (a.op === 'browser.batch') return stop === 'permission_denied' ? { error: { code: stop } }
      : { tab_id: 7, nav_seq: 1, completed: 1, stop, snapshot: snapshot(nodes) };
  } });
  const r = await run(fill, { tab_id: 7, fields: [{ name: 'Name', value: 'Ada' }, { name: 'City', value: 'Paris' }], submit: 'Send' }, h);
  assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'form_barrier'); assert.equal(h.calls.filter(c => c.op === 'browser.batch').length, 1);
  assert.equal(h.calls.some(c => c.op === 'browser.commit'), false); assert.equal(h.calls.at(-1).args.why, 'waiting');
});
test('host credential barrier snapshot retains immediately without recovery effects', async () => {
  const h = host({ nodes: [control('name', 'textbox', 'Name')], intercept(a) {
    if (a.op === 'browser.batch') return { tab_id: 7, nav_seq: 1, completed: 0, stop: 'error', snapshot: snapshot([control('s', 'textbox', '[redacted]')]) };
  } });
  const r = await run(fill, { tab_id: 7, fields: [{ name: 'Name', value: 'Ada' }] }, h);
  assert.equal(r.prompt.type, 'credential_handoff'); assert.equal(h.calls.at(-1).op, 'browser.keep');
});
test('unobservable checkbox triage hands off without toggling or committing', async () => {
  const h = host({ nodes: [control('a', 'checkbox', 'Invoice Alpha'), control('b', 'checkbox', 'Invoice Beta'),
    control('c', 'checkbox', 'Other'), control('archive', 'button', 'Archive')] });
  const r = await run(triage, { tab_id: 7, match: 'Invoice', action: 'Archive' }, h);
  assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'selection_state_unavailable');
  assert.deepEqual(ops(h), ['browser.snapshot', 'browser.keep']);
});
test('triage with no rows produces typed no_progress, no irreversible action', async () => {
  const h = host(); const r = await run(triage, { tab_id: 7, match: 'Invoice', action: 'Delete',
    selection: { rowPrefix: 'Row ', selected: 'yes', unselected: 'no', countTemplate: '{count} selected' } }, h);
  assert.equal(r.outcome, 'no_progress'); assert.equal(h.calls.length, 1);
});
test('comparison returns side-by-side structured tables from task-grouped pages', async () => {
  const h = host(); const urls = ['https://a.test/', 'https://b.test/'];
  const r = await run(compare, { urls }, h);
  assert.equal(r.outcome, 'completed'); assert.deepEqual(r.data.pages.map(p => p.url), urls);
  assert.deepEqual(r.data.pages[0].rows, [['Name', 'Price'], ['Widget', '10']]);
  assert.equal(h.calls.filter(c => c.op === 'browser.keep').length, 2);
  assert.deepEqual(h.calls.filter(c => c.op === 'browser.open').map(c => c.args.task_label), ['Browser comparison', 'Browser comparison']);
});
for (const stop of ['dialog', 'permission_denied', 'error', 'conflict']) test(`${stop} recovery refreshes snapshot and retains with typed prompt`, async () => {
  const h = host(); const r = await run(recover, { tab_id: 7, stop }, h);
  assert.equal(r.outcome, 'refused'); assert.deepEqual(ops(h), ['browser.snapshot', 'browser.keep']);
  assert.equal(h.calls[1].args.why, 'waiting'); assert.ok(r.prompt.type);
});
test('sensitive barrier recovery isolates exactly one explicitly requested commit', async () => {
  const h = host({ nodes: [control('d', 'button', 'Delete')] });
  const r = await run(recover, { tab_id: 7, stop: 'permission_denied', commitTarget: 'Delete', summary: 'Delete selected rows' }, h);
  assert.equal(r.outcome, 'completed'); assert.deepEqual(ops(h), ['browser.snapshot', 'browser.commit', 'browser.keep']);
});
test('navigated recovery reanchors by exact label on fresh snapshot', async () => {
  const h = host({ snapshots: [snapshot([control('fresh', 'link', 'Details')], { nav_seq: 2 })], nodes: [] });
  const r = await run(recover, { tab_id: 7, stop: 'navigated', resumeTarget: 'Details' }, h);
  assert.equal(r.outcome, 'completed'); assert.equal(h.calls[1].args.nav_seq, 2); assert.equal(h.calls[1].args.steps[0].ref, 'fresh');
});
test('person declining commit is a final refusal, no retry', async () => {
  const h = host({ nodes: [control('d', 'button', 'Delete')], intercept(a) {
    if (a.op === 'browser.commit') return { status: 'failed', error: { code: 'permission_denied', message: 'Person declined' } };
  } });
  const r = await run(recover, { tab_id: 7, stop: 'permission_denied', commitTarget: 'Delete', summary: 'Delete selected rows' }, h);
  assert.equal(r.outcome, 'refused'); assert.equal(h.calls.filter(c => c.op === 'browser.commit').length, 1);
});
