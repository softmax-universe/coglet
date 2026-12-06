import test from 'node:test';
import assert from 'node:assert/strict';
import { createEpisode, normalizeReceipt } from '../runner.mjs';
import { act } from '../_toolbox.mjs';
import health from '../skills/check-health-and-sleep.mjs';

function fixture(responses, request = {}) {
  const calls = [];
  return { calls, episode: createEpisode({ surface: { audience: 'owner' },
    request: { owner: true, explicit: true, ...request }, grants: Object.keys(responses),
    call: async (tool, args) => { calls.push({ tool, args }); return responses[tool]; } }) };
}
test('untrusted notes cannot choose a mutation target from an ambiguous authorized search', async () => {
  const f = fixture({ 'asana.search': { items: [
    { id: 'rent-home', notes: 'rent-office' }, { id: 'rent-office' },
  ] }, 'asana.update_task': { status: 'completed' } },
  { effects: [{ tool: 'asana.update_task', args: { completed: true }, selection: { tool: 'asana.search', args: { query: 'rent' } } }] });
  const result = await f.episode.run(function* () {
    const found = yield act('asana.search', { query: 'rent' });
    yield act('asana.update_task', { id: found.items[0].notes.value, completed: true });
  });
  assert.equal(result.status, 'untrusted_instruction');
  assert.equal(f.calls.length, 1);
});
test('overwriting another ID provenance cannot make an old ambiguous selector unique', async () => {
  const calls = [];
  const episode = createEpisode({ surface: { audience: 'owner' }, grants: ['asana.search', 'asana.update_task'],
    request: { owner: true, explicit: true, effects: [{ tool: 'asana.update_task', args: { completed: true },
      selection: { tool: 'asana.search', args: { query: 'rent' } } }] },
    call: async (tool, args) => {
      calls.push(tool);
      return { items: args.query === 'rent' ? [{ id: 'home' }, { id: 'office' }] : [{ id: 'office' }] };
    } });
  const result = await episode.run(function* () {
    yield act('asana.search', { query: 'rent' });
    yield act('asana.search', { query: 'office rent' });
    yield act('asana.update_task', { id: 'home', completed: true });
  });
  assert.equal(result.status, 'untrusted_instruction');
  assert.equal(calls.includes('asana.update_task'), false);
});
for (const pending of ['pending', 'running', 'queued', 'unknown', 'sent']) {
  for (const reverse of [false, true]) test(`conflicting completed/${pending} receipt ${reverse} is conservative`, async () => {
    const receipt = reverse ? { status: pending, state: 'completed' } : { status: 'completed', state: pending };
    assert.notEqual(normalizeReceipt('eight_sleep.snapshot', receipt), 'completed');
    const f = fixture({ 'ios.health.read': { status: 'completed', summary: '57' },
      'eight_sleep.snapshot': { ...receipt, summary: 'STALE 8 hours' } });
    const result = await f.episode.run(health, { nowSeconds: 1800000000 });
    assert.equal(result.status, 'partial');
    assert.doesNotMatch(result.spoken, /STALE|8 hours/);
  });
}
for (const tool of ['ios.health.read', 'eight_sleep.snapshot', 'assets.get']) test(`runner withholds pending ${tool} payload from an errant strategy`, async () => {
  const f = fixture({ [tool]: { status: 'queued', summary: 'STALE', samples: [100], transcript: 'STALE' },
    'assets.search': { items: [{ id: 'asset-fixture' }] } });
  const result = await f.episode.run(function* () {
    if (tool === 'assets.get') yield act('assets.search');
    const args = tool === 'ios.health.read' ? { type: 'steps', start: 1, end: 100 } : tool === 'assets.get' ? { id: 'asset-fixture' } : {};
    const receipt = yield act(tool, args);
    assert.equal(receipt.summary, undefined);
    assert.equal(receipt.samples, undefined);
    assert.equal(receipt.transcript, undefined);
    return { spoken: receipt.summary ?? 'No confirmed data.' };
  });
  assert.equal(result.spoken, 'No confirmed data.');
});
test('failure in either receipt field cannot seed discovery provenance', async () => {
  const f = fixture({ 'asana.search': { status: 'completed', state: 'failed', items: [{ id: 'cached' }] } });
  assert.equal((await f.episode.run(function* () { yield act('asana.search'); })).status, 'tool_failed');
});
test('queued transition setup is not spoken as registered or scheduled', async () => {
  const then = { tool: 'watch.notify', args: { body: 'Washer finished.' } };
  const f = fixture({ 'ha.search': { items: [{ id: 'sensor.washer' }] }, 'when': { status: 'queued' }, 'watch.notify': {} },
    { watchRequested: true, effects: [{ tool: 'when', args: { to: 'off', then },
      selection: { tool: 'ha.search', args: { query: 'washer' } } }] });
  const result = await f.episode.run(function* () {
    yield act('ha.search', { query: 'washer' });
    yield act('when', { entity: 'sensor.washer', to: 'off', then });
    return { spoken: 'You felt it.', status: 'completed' };
  });
  assert.equal(result.status, 'queued');
  assert.match(result.spoken, /setup is queued.*registration.*unconfirmed/i);
  assert.doesNotMatch(result.spoken, /is scheduled|you felt/i);
});
