import test from 'node:test';
import assert from 'node:assert/strict';
import { createEpisode } from '../runner.mjs';
import { act } from '../_toolbox.mjs';
import triage from '../skills/triage-daily-plate.mjs';
const surface = { audience: 'owner' };
test('reply inventory IDs are redacted in task-only mutation summaries', async () => {
  const episode = createEpisode({ surface, request: { owner: true, explicit: true,
    taskChange: { kind: 'create', fields: { name: 'Buy milk' } },
    effects: [{ tool: 'asana.create_task', args: { name: 'Buy milk' } }] },
    grants: ['asana.my_tasks', 'email.pending_replies', 'asana.create_task'],
    call: async tool => tool === 'asana.my_tasks' ? { items: [{ id: 'task_local_ref_Az', name: 'Pay rent reply_local_ref_Bz' }] }
      : tool === 'email.pending_replies' ? { status: 'completed', items: [{ id: 'reply_local_ref_Bz' }] }
      : { status: 'completed' } });
  const result = await episode.run(triage);
  assert.equal(result.status, 'completed');
  assert.match(result.spoken, /Pay rent.*1 replies pending/);
  assert.doesNotMatch(result.spoken, /reply_local_ref_Bz|task_local_ref_Az/);
});
test('nested detail IDs redact speech without authorizing subtask actions', async () => {
  for (const mutate of [false, true]) {
    const episode = createEpisode({ surface, request: { owner: true, explicit: true },
      grants: ['asana.search', 'asana.task', 'asana.update_task'], call: async tool => tool === 'asana.search'
        ? { items: [{ id: 'parent_local_ref_Az' }] }
        : { status: 'completed', subtasks: [{ id: 'child_local_ref_Bz' }], notes: { entity_id: 'entity_local_ref_Cz' } } });
    const result = await episode.run(function* () {
      yield act('asana.search');
      yield act('asana.task', { id: 'parent_local_ref_Az' });
      if (mutate) yield act('asana.update_task', { id: 'child_local_ref_Bz', completed: true });
      return { spoken: 'Details child_local_ref_Bz entity_local_ref_Cz' };
    });
    assert.equal(result.status, mutate ? 'unobserved_id' : 'completed');
    assert.doesNotMatch(result.spoken, /child_local_ref_Bz|entity_local_ref_Cz/);
  }
});
test('pending reply redaction IDs do not authorize thread access', async () => {
  const episode = createEpisode({ surface, request: { owner: true }, grants: ['email.pending_replies', 'email.thread'],
    call: async () => ({ status: 'queued', items: [{ id: 'reply_local_ref_Bz' }] }) });
  const result = await episode.run(function* () {
    yield act('email.pending_replies');
    yield act('email.thread', { id: 'reply_local_ref_Bz' });
  });
  assert.equal(result.status, 'unobserved_id');
});
test('empty nested IDs do not corrupt spoken summaries', async () => {
  const episode = createEpisode({ surface, request: { owner: true }, grants: ['eight_sleep.snapshot'],
    call: async () => ({ status: 'completed', summary: 'Eight hours', metadata: { id: '', ids: [''] } }) });
  const result = await episode.run(function* () {
    const sleep = yield act('eight_sleep.snapshot');
    return { spoken: sleep.summary };
  });
  assert.equal(result.spoken, 'Eight hours');
});
