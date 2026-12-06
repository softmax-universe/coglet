import test from 'node:test';
import assert from 'node:assert/strict';
import { skillRequest } from '../skill-recall.js';
import { loadPhraseIndex, checkTask } from '../library.mjs';
import { config } from './fixture.mjs';
const auth = { requester: config.owner, owner: config.owner };
for (const [text, expected] of [
  ['please gather wood 4', { skill: 'gather-wood', params: { count: 4 } }],
  ['get some wood total 12', { skill: 'gather-wood', params: { total: 12 } }],
  ['go to -12,64,8', { skill: 'go-to', params: { x: -12, y: 64, z: 8 } }],
  ['go to p_Alice', { skill: 'go-to', params: { player: 'p_Alice' } }],
  ['come here', { skill: 'go-to', params: { player: config.owner } }],
  ['follow me for 90 seconds', { skill: 'follow-friend', params: { player: config.owner, seconds: 90 } }],
  ['i am stuck', { skill: 'unstick', params: {} }],
  ['BUILD A HUT at 5 64 5', { skill: 'build-shelter', params: { x: 5, y: 64, z: 5 } }],
  ['stash items minecraft:oak_log 4 at 2 64 0', { skill: 'scout-stash', params: { mode: 'stash', item: 'minecraft:oak_log', count: 4, chest: { x: 2, y: 64, z: 0 } } }],
  ['get it from the chest minecraft:oak_log 4', { skill: 'scout-stash', params: { mode: 'fetch', item: 'minecraft:oak_log', count: 4 } }],
  ['haul items minecraft:oak_log 70 from 2 64 0 to 10 64 0', { skill: 'haul', params: { item: 'minecraft:oak_log', count: 70, source: { x: 2, y: 64, z: 0 }, destination: { x: 10, y: 64, z: 0 } } }],
]) test(`phrase recall: ${text}`, () => assert.deepEqual(skillRequest(text, auth), expected));
for (const text of ['do not gather wood', 'gather wood and build a hut', 'gather wood tomorrow', 'can you gather wood?', 'gather wood 999', 'gather wood 0', 'go to 1.5 64 2', 'go to 1 64', 'go to Alice', 'follow me for 0 seconds', '"gather wood"', 'Alice said gather wood', 'stash items oak_log 4', 'explore for diamonds', 'haul items minecraft:dirt 4 from 1 2 3 to 1 2', 'please stop follow me']) test(`unhandled language never acts: ${text}`, () => assert.equal(skillRequest(text, auth), null));
test('only authorized owner may phrase-dispatch', () => {
  assert.equal(skillRequest('gather wood', { ...auth, requester: 'p_stranger' }), null);
  assert.equal(skillRequest('gather wood'), null);
});
test('all twenty editable skill files contribute phrases; params reject typos, wrong identifiers and partial coordinates', () => {
  assert.equal(new Set(loadPhraseIndex().map(p => p.skill)).size, 20);
  for (const task of [
    { skill: 'go-to', params: { x: 1 } },
    { skill: 'go-to', params: { x: 1, z: 2, player: 'p_owner' } },
    { skill: 'gather-wood', params: { count: 2, total: 4 } },
    { skill: 'gather-wood', params: { coutn: 2 } },
    { skill: '../../etc/passwd', params: {} },
    { skill: 'haul', params: { item: 'oak_log' } },
  ]) assert.throws(() => checkTask({ id: 'params', ...task }));
});
