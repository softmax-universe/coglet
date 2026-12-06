import test from 'node:test';
import assert from 'node:assert/strict';
import { createEpisode } from '../runner.mjs';
import { act } from '../_toolbox.mjs';

const surface = { audience: 'owner' };
test('independent live discovery selectors retain exact owner authorization for one shared ID', async () => {
  const calls = [];
  let bills = 0;
  const episode = createEpisode({ surface, request: { owner: true, explicit: true,
    effects: [{ tool: 'asana.update_task', args: { completed: true },
      selection: { tool: 'asana.search', args: { query: 'rent' } } }] },
    grants: ['asana.search', 'asana.update_task'], call: async (tool, args) => {
      calls.push({ tool, args });
      if (tool === 'asana.update_task') return { status: 'completed' };
      if (args.query === 'bills' && bills++ > 0) return { items: [] };
      return { items: [{ id: 'opaque-task-fixture' }] };
    } });
  const result = await episode.run(function* () {
    yield act('asana.search', { query: 'rent' });
    yield act('asana.search', { query: 'bills' });
    yield act('asana.search', { query: 'bills' });
    yield act('asana.update_task', { id: 'opaque-task-fixture', completed: true });
  });
  assert.equal(result.status, 'completed');
  assert.equal(calls.filter(c => c.tool === 'asana.update_task').length, 1);
});
for (const useReference of [false, true]) test(`superseded ID stays redacted but cannot be read, useReference=${useReference}`, async () => {
  let searches = 0;
  const calls = [];
  const episode = createEpisode({ surface, request: { owner: true }, grants: ['asana.search', 'asana.task'],
    call: async tool => {
      calls.push(tool);
      return { items: searches++ === 0 ? [{ id: 'opaque-task-fixture' }] : [] };
    } });
  const result = await episode.run(function* () {
    yield act('asana.search', { query: 'rent' });
    yield act('asana.search', { query: 'rent' });
    if (useReference) yield act('asana.task', { id: 'opaque-task-fixture' });
    return { spoken: 'Task opaque-task-fixture' };
  });
  assert.equal(result.status, useReference ? 'unobserved_id' : 'completed');
  assert.doesNotMatch(result.spoken, /opaque-task-fixture/);
  assert.equal(calls.includes('asana.task'), false);
});
