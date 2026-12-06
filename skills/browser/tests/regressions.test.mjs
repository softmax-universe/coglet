import test from 'node:test';
import assert from 'node:assert/strict';
import { runSkill } from '../runner.mjs';
import { recall, runRequest } from '../skill-recall.mjs';
import { act, batchAct, terminal, snapshotAct, keepAct, normalizeSnapshot } from '../_toolbox.mjs';
import fill from '../skills/fill-form-safely.mjs';
import triage from '../skills/triage-list-and-commit.mjs';
import extract from '../skills/open-and-extract.mjs';
import compare from '../skills/compare-tabs-table.mjs';
import { capabilities, control, snapshot, host } from './support.mjs';

for (const options of [{ health: null }, { capabilities: null }, { capabilities: {} }, { health: [] }]) {
  test('invalid runner options return a typed refusal', async () => {
    const h = host(); const r = await runSkill({ skill: extract, transport: h.transport, capabilities, ...options });
    assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 0);
  });
}
for (const token of ['7.5', '7-8', '7/9', '-7', '7e2', '7x']) {
  test(`numeric token ${token} is rejected intact, never repaired`, () => {
    assert.equal(recall(`extract text tab ${token}`), null);
    assert.equal(recall(`extract text https://example.test/ pages ${token}`), null);
  });
}
test('quoted field URLs and identifiers never change the navigation target', () => {
  const r = recall('fill form tab 7 "Website"="https://unrelated.test/" "Comment"="tab 8"');
  assert.equal(r.params.tab_id, 7); assert.equal(r.params.url, undefined);
});
for (const role of ['textbox', 'checkbox']) test(`actual/native or ARIA ${role} checkbox input hands off without toggle`, async () => {
  const h = host({ nodes: [control('e1', role, 'Agree', { value: 'on' })] });
  const r = await runSkill({ skill: fill, params: { tab_id: 7, fields: [{ name: 'Agree', value: true }] }, transport: h.transport, capabilities });
  assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'selection_state_unavailable');
  assert.deepEqual(h.calls.map(c => c.op), ['browser.snapshot', 'browser.keep']);
});
test('barrier cannot disappear behind unrelated successful batch and keep', async () => {
  let batches = 0;
  const h = host({ intercept(a) { if (a.op === 'browser.batch') return { tab_id: 7, nav_seq: 1,
    completed: batches++ === 0 ? 0 : 1, stop: batches === 1 ? 'error' : 'done', snapshot: snapshot() }; } });
  function strategy(obs, mem) {
    if (!mem.phase) return snapshotAct(7, { phase: 1 });
    if (mem.phase === 1) return batchAct(obs.snapshot, [{ kind: 'scroll', dy_px: 1 }], { phase: 2 });
    if (mem.phase === 2) return batchAct(obs.snapshot, [{ kind: 'scroll', dy_px: 2 }], { phase: 3 });
    if (mem.phase === 3) return keepAct(7, 'result', { phase: 4 });
    return terminal('completed', 'incorrect_claim');
  }
  const r = await runSkill({ skill: strategy, transport: h.transport, capabilities });
  assert.equal(r.outcome, 'refused'); assert.equal(r.detail, 'unresolved_host_barrier');
});
test('large CBOR u64 tab/nav IDs remain exact throughout runner', async () => {
  const id = 18446744073709551615n;
  const s = snapshot([], { tab_id: id, nav_seq: id });
  const calls = [];
  const r = await runSkill({ skill: extract, params: { tab_id: id }, capabilities, transport: async a => {
    calls.push(a);
    if (a.op === 'browser.snapshot') return s;
    if (a.op === 'browser.extract') return { tab_id: id, nav_seq: id, text: 'Public', truncated: false };
    return {};
  } });
  assert.equal(r.outcome, 'completed'); assert.ok(calls.every(a => a.args.tab_id === id));
});
test('truncated snapshots halt before any extraction or mutation', async () => {
  const h = host({ intercept(a) { if (a.op === 'browser.snapshot') return snapshot([], { truncated: true }); } });
  const r = await runSkill({ skill: extract, params: { tab_id: 7 }, capabilities, transport: h.transport });
  assert.equal(r.prompt.type, 'snapshot_truncated'); assert.equal(h.calls.at(-1).args.why, 'waiting');
});
test('no-op pagination produces typed no_progress rather than duplicate success', async () => {
  const h = host({ nodes: [control('n', 'link', 'Next')] });
  const r = await runSkill({ skill: extract, params: { tab_id: 7, nextLabel: 'Next', maxPages: 3 }, capabilities, transport: h.transport });
  assert.equal(r.outcome, 'no_progress'); assert.equal(r.prompt.type, 'pagination_no_progress'); assert.equal(h.calls.at(-1).args.why, 'waiting');
});

const selection = { rowPrefix: 'Row: ', selected: 'yes', unselected: 'no', countTemplate: '{count} selected' };
function selectableHost({ countOffset = 0, ignoreChanges = false, failBatch = false } = {}) {
  // These are actual native <select> wire shapes: role=combobox and value is
  // the selected option value, unlike a checkbox's unobservable checked state.
  const nodes = [control('a', 'combobox', 'Row: Invoice Alpha', { value: 'yes' }),
    control('b', 'combobox', 'Row: Invoice Beta', { value: 'no' }),
    control('c', 'combobox', 'Row: Personal mail', { value: 'yes' }),
    control('archive', 'button', 'Archive')];
  const make = () => snapshot([...nodes, control('count', 'p', `${nodes.filter(n => n.value === 'yes').length + countOffset} selected`, { interactive: false })]);
  return host({ nodes, intercept(a) {
    if (a.op === 'browser.snapshot') return make();
    if (a.op === 'browser.batch') {
      if (failBatch) return { tab_id: 7, nav_seq: 1, completed: 0, stop: 'error', snapshot: make() };
      if (!ignoreChanges) for (const step of a.args.steps) nodes.find(n => n.ref === step.ref).value = step.option;
      return { tab_id: 7, nav_seq: 1, completed: a.args.steps.length, stop: 'done', snapshot: make() };
    }
  } });
}
test('triage idempotently selects matches, clears unmatched preselection, verifies global count, then commits once', async () => {
  const h = selectableHost();
  const r = await runSkill({ skill: triage, params: { tab_id: 7, match: 'Invoice', action: 'Archive', selection }, transport: h.transport, capabilities });
  assert.equal(r.outcome, 'completed');
  assert.deepEqual(h.calls.find(c => c.op === 'browser.batch').args.steps,
    [{ kind: 'select', ref: 'b', option: 'yes' }, { kind: 'select', ref: 'c', option: 'no' }]);
  const commits = h.calls.filter(c => c.op === 'browser.commit');
  assert.equal(commits.length, 1); assert.equal(commits[0].args.summary, 'Archive 2 matching rows');
});
for (const [options, prompt, outcome] of [
  [{ countOffset: 1 }, 'selection_count_unverified', 'refused'],
  [{ ignoreChanges: true }, 'selection_no_progress', 'no_progress'],
  [{ failBatch: true }, 'triage_barrier', 'refused'],
]) test(`triage ${prompt} never commits`, async () => {
  const h = selectableHost(options);
  const r = await runSkill({ skill: triage, params: { tab_id: 7, match: 'Invoice', action: 'Archive', selection }, transport: h.transport, capabilities });
  assert.equal(r.outcome, outcome); assert.equal(r.prompt.type, prompt); assert.equal(h.calls.some(c => c.op === 'browser.commit'), false);
});
test('recall parses explicit observable-selection configuration', () => {
  const r = recall('triage list tab 7 match "Invoice" action "Archive" rows "Row: " selected "yes" unselected "no" count "{count} selected"');
  assert.deepEqual(r.params.selection, selection);
});
test('normalization exposes only non-protected combobox selection state', () => {
  const s = normalizeSnapshot(snapshot([control('a', 'combobox', 'Row: Item', { value: 'yes' }),
    control('b', 'combobox', '[redacted]', { value: 'SECRET' }), control('c', 'textbox', 'Name', { value: 'PRIVATE' })]), selection);
  assert.equal(s.nodes[0].selectionValue, 'yes'); assert.equal(s.nodes[1].selectionValue, undefined);
  assert.equal(s.nodes[2].value, undefined); assert.equal(JSON.stringify(s).includes('SECRET'), false);
});

for (const source of ['browser.open', 'browser.snapshot', 'browser.batch']) {
  test(`${source} receipts cannot bypass normalized snapshot value removal`, async () => {
    const h = host({ nodes: [control('a', 'textbox', 'Name', { value: 'PRIVATE' }),
      control('b', 'combobox', 'Row: Item', { value: 'yes' })] });
    function strategy(obs, mem) {
      if (!mem.phase) return source === 'browser.open'
        ? act('browser.open', { url: 'https://example.test/' }, { phase: 'observed' })
        : snapshotAct(7, { phase: source === 'browser.batch' ? 'batch' : 'observed' });
      if (mem.phase === 'batch') return batchAct(obs.snapshot, [{ kind: 'scroll', dy_px: 1 }], { phase: 'observed' });
      const tree = source === 'browser.batch' ? obs.receipt.snapshot : obs.receipt;
      assert.equal(tree.nodes[0].value, undefined);
      assert.equal(obs.snapshot.nodes[0].value, undefined);
      assert.equal(tree.nodes[1].selectionValue, 'yes');
      return terminal('completed', 'normalized', { tree });
    }
    const r = await runSkill({ skill: strategy, params: { selection }, transport: h.transport, capabilities });
    assert.equal(r.outcome, 'completed'); assert.equal(JSON.stringify(r).includes('PRIVATE'), false);
  });
}

test('recall never drops false boolean field before final submission', async () => {
  const h = host({ nodes: [control('n', 'textbox', 'Name'), control('a', 'textbox', 'Agree'), control('s', 'button', 'Send')] });
  const r = await runRequest('fill form safely tab 7 "Name"="Ada" "Agree"=false submit "Send"', { transport: h.transport, capabilities });
  assert.equal(r.outcome, 'refused'); assert.equal(r.prompt.type, 'selection_state_unavailable');
  assert.deepEqual(h.calls.map(a => a.op), ['browser.snapshot', 'browser.keep']);
});
for (const assignment of ['"Agree"=falsex', '"Agree"=0', '"Agree"=', '"Agree"="unterminated', '"Agree"=true,']) {
  test(`malformed or unsupported assignment refuses intact: ${assignment}`, () => {
    assert.equal(recall(`fill form safely tab 7 "Name"="Ada" ${assignment} submit "Send"`), null);
  });
}
for (const request of [
  'fill form safely tab 7 "Name"="Ada" "Agree" false submit "Send"',
  'fill form safely tab 7 "Name"="Ada" without submit "Send"',
  'fill form safely tab 7 "Name"="Ada" submit "Send" but do not submit',
  'fill form safely tab 7 "Name"="Ada" submit "Send" submit "Delete"',
  'triage list tab 7 match "Invoice" without action "Archive"',
  'archive matching "Invoice" tab 7 action "Delete" rows "Row: " selected "yes" unselected "no" count "{count} selected"',
  'delete matching "Invoice" tab 7 action "Approve"',
  'approve matching "Invoice" tab 7 action "Archive"',
  'recover browser barrier tab 7 without commit "Delete" summary "Delete rows"',
  'extract text tab 7 tab 8',
  'compare tabs https://a.test/ https://b.test/ then delete everything',
]) test('whole-command recall refuses malformed, ambiguous or negated intent before dispatch', async () => {
  const h = host(); const r = await runRequest(request, { transport: h.transport, capabilities });
  assert.equal(r.outcome, 'refused'); assert.equal(h.calls.length, 0);
});
test('editable ARIA combobox text is not exposed as native selection state', async () => {
  const h = host({ nodes: [control('a', 'combobox', 'Search', { value: 'PRIVATE_TYPED_TEXT' }),
    control('b', 'combobox', 'Row: Search', { value: 'OTHER_PRIVATE_TEXT' })] });
  function strategy(obs, mem) {
    if (!mem.phase) return snapshotAct(7, { phase: 1 });
    assert.equal(obs.snapshot.nodes[0].selectionValue, undefined);
    assert.equal(obs.snapshot.nodes[1].selectionValue, undefined);
    return terminal('completed', 'sanitized', obs.receipt);
  }
  const r = await runSkill({ skill: strategy, params: { selection }, transport: h.transport, capabilities });
  assert.equal(r.outcome, 'completed'); assert.equal(JSON.stringify(r).includes('PRIVATE'), false);
});
for (const skill of [extract, compare]) test(`${skill.name} empty extraction is typed no_progress`, async () => {
  const h = host({ intercept(a, s) { if (a.op === 'browser.extract') return { tab_id: s.tab_id, nav_seq: s.nav_seq, text: '', truncated: false }; } });
  const r = await runSkill({ skill, params: { tab_id: 7, urls: ['https://a.test/', 'https://b.test/'] }, transport: h.transport, capabilities });
  assert.equal(r.outcome, 'no_progress'); assert.equal(r.prompt.type, 'empty_extraction');
  assert.equal(h.calls.at(-1).args.why, 'waiting');
});
