import test from 'node:test';
import assert from 'node:assert/strict';
import { createEpisode } from '../runner.mjs';
import { act } from '../_toolbox.mjs';
import asset from '../skills/find-and-show-asset.mjs';
import health from '../skills/check-health-and-sleep.mjs';

function fixture(responses, effects = []) {
  const calls = [];
  const episode = createEpisode({ surface: { audience: 'owner' },
    request: { owner: true, explicit: true, effects }, grants: Object.keys(responses),
    call: async (tool, args) => { calls.push({ tool, args }); return responses[tool]; } });
  return { episode, calls };
}
for (const status of ['pending', 'running', 'queued', 'unknown', undefined]) {
  test(`asset ${status} retrieval cannot satisfy strategy or runner show fence`, async () => {
    for (const strategy of [asset, function* () {
      yield act('assets.search');
      yield act('assets.get', { id: 'asset-fixture' });
      yield act('displays.list');
      yield act('assets.show', { id: 'asset-fixture', on: 'display-fixture' });
    }]) {
      const f = fixture({ 'assets.search': { items: [{ id: 'asset-fixture' }] },
        'assets.get': { status, transcript: 'stale untrusted content' },
        'displays.list': { items: [{ id: 'display-fixture', audience: 'owner', available: true, ownerDefault: true }] },
        'assets.show': { status: 'completed' } });
      const result = await f.episode.run(strategy);
      assert.notEqual(result.status, 'completed');
      assert.doesNotMatch(result.spoken, /asset is displayed/);
      assert.equal(f.calls.some(c => c.tool === 'assets.show'), false);
    }
  });
  test(`sleep ${status} snapshot never speaks stale measurements`, async () => {
    const f = fixture({ 'ios.health.read': { status: 'completed', summary: '57' },
      'eight_sleep.snapshot': { status, summary: 'STALE 8 hours, excellent recovery' } });
    const result = await f.episode.run(health, { nowSeconds: 1800000000 });
    assert.equal(result.status, 'partial');
    assert.match(result.spoken, /sleep and recovery: queued or unconfirmed/i);
    assert.doesNotMatch(result.spoken, /STALE|8 hours|excellent/);
  });
}
for (const tool of ['asana.search', 'assets.search', 'ha.search', 'email.search', 'displays.list']) {
  test(`pending discovery ${tool} does not seed provenance`, async () => {
    const f = fixture({ [tool]: { status: 'pending', items: [{ id: 'unconfirmed-id' }] } });
    const result = await f.episode.run(function* () { yield act(tool); return { status: 'completed' }; });
    assert.equal(result.status, 'tool_pending');
    assert.equal(f.calls.length, 1);
  });
}
