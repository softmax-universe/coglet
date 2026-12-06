import test from 'node:test';
import assert from 'node:assert/strict';
import { createEpisode } from '../runner.mjs';
import { act } from '../_toolbox.mjs';
import triage from '../skills/triage-daily-plate.mjs';

const surface = { audience: 'owner' };
for (const status of ['pending', 'running', 'queued', 'unknown', null]) test(`triage suppresses unconfirmed reply count: ${status}`, async () => {
  const episode = createEpisode({ surface, request: { owner: true },
    grants: ['asana.my_tasks', 'email.pending_replies'], call: async tool =>
      tool === 'asana.my_tasks' ? { items: [] } : { status, items: [{ id: 'stale-reply' }] } });
  const result = await episode.run(triage);
  assert.equal(result.status, 'partial');
  assert.match(result.spoken, /pending-reply count is queued or unavailable/);
  assert.doesNotMatch(result.spoken, /1 replies|0 replies|stale-reply/);
});
for (const receipt of [{ status: 'pending' }, { status: 'running' }, { status: 'registered', state: 'running' }, { status: 'registered' }]) {
  test(`transition speech distinguishes registration readiness ${JSON.stringify(receipt)}`, async () => {
    const then = { tool: 'watch.notify', args: { body: 'Washer finished.' } };
    const episode = createEpisode({ surface, request: { owner: true, explicit: true, watchRequested: true,
      effects: [{ tool: 'when', args: { to: 'off', then }, selection: { tool: 'ha.search', args: { query: 'washer' } } }] },
      grants: ['ha.search', 'when', 'watch.notify'], call: async tool => tool === 'ha.search' ? { items: [{ id: 'sensor.washer' }] } : receipt });
    const result = await episode.run(function* () {
      yield act('ha.search', { query: 'washer' });
      yield act('when', { entity: 'sensor.washer', to: 'off', then });
    });
    assert.equal(result.status, 'scheduled');
    if (receipt.status === 'registered' && receipt.state === undefined) {
      assert.match(result.spoken, /notification is scheduled/);
      assert.doesNotMatch(result.spoken, /registration.*unconfirmed/);
    } else assert.match(result.spoken, /setup is scheduled.*registration.*unconfirmed/);
  });
}
for (const flag of ['ok', 'suspended']) for (const value of [null, 1, 'true', undefined]) test(`malformed ${flag}=${value} is not synchronous inventory`, async () => {
  const episode = createEpisode({ surface, request: { owner: true }, grants: ['asana.search'],
    call: async () => ({ items: [{ id: 'cached-task' }], [flag]: value }) });
  assert.equal((await episode.run(function* () { yield act('asana.search'); })).status, 'invalid_result');
});
