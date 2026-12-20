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
for (const receipt of [{ status: 'completed' }, { status: 'success', items: 'bad' }, { status: 'completed', items: [null] }]) test(`triage requires valid reply inventory ${JSON.stringify(receipt)}`, async () => {
  const episode = createEpisode({ surface, request: { owner: true }, grants: ['asana.my_tasks', 'email.pending_replies'],
    call: async tool => tool === 'asana.my_tasks' ? { items: [] } : receipt });
  const result = await episode.run(triage);
  assert.equal(result.status, 'invalid_result');
  assert.doesNotMatch(result.spoken, /replies pending/);
});
test('completed task mutation does not hide queued reply-count partial result', async () => {
  const episode = createEpisode({ surface, request: { owner: true, explicit: true,
    taskChange: { query: 'rent', fields: { completed: true } },
    effects: [{ tool: 'asana.update_task', args: { completed: true }, selection: { tool: 'asana.search', args: { query: 'rent' } } }] },
    grants: ['asana.my_tasks', 'email.pending_replies', 'asana.search', 'asana.update_task'],
    call: async tool => tool === 'asana.update_task' ? { status: 'completed' }
      : tool === 'asana.search' ? { items: [{ id: 'rent' }] }
      : tool === 'email.pending_replies' ? { status: 'queued', items: [{ id: 'stale' }] } : { items: [] } });
  const result = await episode.run(triage);
  assert.equal(result.status, 'partial');
  assert.match(result.spoken, /task change is complete.*tasks overdue or due today.*pending-reply count is queued or unavailable/);
});
for (const pending of [false, true]) test(`task create preserves redacted daily plate and reply availability, pending=${pending}`, async () => {
  const episode = createEpisode({ surface, request: { owner: true, explicit: true,
    taskChange: { kind: 'create', fields: { name: 'Buy milk' } },
    effects: [{ tool: 'asana.create_task', args: { name: 'Buy milk' } }] },
    grants: ['asana.my_tasks', 'email.pending_replies', 'asana.create_task'],
    call: async tool => tool === 'asana.create_task' ? { status: 'completed' }
      : tool === 'email.pending_replies' ? { status: pending ? 'queued' : 'completed', items: [{ id: 'reply-local-fixture' }] }
      : { items: [{ id: 'opaque-task-fixture', name: 'Pay rent opaque-task-fixture' }] } });
  const result = await episode.run(triage);
  assert.equal(result.status, pending ? 'partial' : 'completed');
  assert.match(result.spoken, /task change is complete.*1 tasks overdue or due today: Pay rent/);
  assert.match(result.spoken, pending ? /pending-reply count is queued or unavailable/ : /1 replies pending/);
  assert.doesNotMatch(result.spoken, /opaque-task-fixture/);
});
test('unknown haptic receipt cannot claim the request was sent or queued', async () => {
  const episode = createEpisode({ surface, request: { owner: true, explicit: true, watchRequested: true,
    effects: [{ tool: 'ios.haptics.play', args: { style: 'light' } }] }, grants: ['ios.haptics.play'], call: async () => ({}) });
  const result = await episode.run(function* () { yield act('ios.haptics.play', { style: 'light' }); });
  assert.equal(result.status, 'unknown');
  assert.match(result.spoken, /outcome is unconfirmed/);
  assert.doesNotMatch(result.spoken, /was sent|is queued/);
});
test('unsupported reassignment IDs are refused rather than guessed', async () => {
  const calls = [];
  const episode = createEpisode({ surface, request: { owner: true, explicit: true,
    effects: [{ tool: 'asana.update_task', args: { assignee: 'unobserved-person' }, selection: { tool: 'asana.search', args: {} } }] },
    grants: ['asana.search', 'asana.update_task'], call: async tool => { calls.push(tool); return { items: [{ id: 'task' }] }; } });
  const result = await episode.run(function* () {
    yield act('asana.search');
    yield act('asana.update_task', { id: 'task', assignee: 'unobserved-person' });
  });
  assert.equal(result.status, 'invalid_action');
  assert.equal(calls.includes('asana.update_task'), false);
});
test('parent reference is not coerced from an array to a discovered ID', async () => {
  const episode = createEpisode({ surface, request: { owner: true, explicit: true }, grants: ['asana.search', 'asana.create_task'],
    call: async () => ({ items: [{ id: 'task' }] }) });
  const result = await episode.run(function* () {
    yield act('asana.search');
    yield act('asana.create_task', { name: 'Child', parent: ['task'] });
  });
  assert.equal(result.status, 'unobserved_id');
});
