import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { evaluateEpisode, scorecardMarkdown, MILESTONES } from '../scorecard.mjs';
export const fixture = async (name = 'passing') => JSON.parse(await readFile(new URL(`./fixtures/${name}.json`, import.meta.url), 'utf8'));
test('offline pass, fail, and missing evidence stay distinct', async () => {
  const pass = evaluateEpisode(await fixture());
  assert.equal(pass.status, 'pass');
  assert.equal(pass.reliability.cogletHealth.total, 1);
  assert.equal(pass.efficiency.promptTokens.total, 30);
  assert.match(scorecardMarkdown(pass), /Status: pass/);
  const fail = evaluateEpisode(await fixture('failing'));
  assert.equal(fail.status, 'fail');
  assert.deepEqual(fail.defects.map(d => d.code), ['totalErrors', 'coglet-health', 'ui-memoryParity']);
  const empty = evaluateEpisode({version: 1, events: []});
  assert.equal(empty.status, 'incomplete');
  assert.equal(empty.passed, false);
});
test('failed model completions fail in direct and bus forms and reach Coach', async () => {
  const { analyze } = await import('../coach.mjs');
  for (const direct of [true, false]) {
    const episode = await fixture();
    episode.events[1] = direct ? {type:'llm.complete',data:{ok:false,ms:80}}
      : {type:'bus',data:{event:{type:'llm.complete',ok:false,ms:80}}};
    const card = evaluateEpisode(episode);
    assert.equal(card.status,'fail');
    assert.equal(card.reliability.failedModelRounds,1);
    assert.ok(analyze([card]).proposals.some(p => p.card.metadata.observer_coach.codes.includes('failedModelRounds')));
  }
});
test('rolling four-turn milestone p50/p95 and prompt growth', async () => {
  const episode = await fixture();
  episode.events = episode.events.filter(e => e.type !== 'turn.latency');
  for (let i = 1; i <= 5; i++) episode.events.push({type: 'turn.latency', data: {id: i,
    ...Object.fromEntries(MILESTONES.map(k => [k, i * 10]))}});
  episode.events.push({type:'llm.complete', data:{ms:100}});
  episode.usage.push({timestamp:200,prompt_tokens:50});
  const card = evaluateEpisode(episode);
  assert.equal(card.status, 'pass');
  assert.deepEqual(card.efficiency.turnLatency.milestones.submit_to_ack_ms, {samples:4,p50:30,p95:50});
  assert.equal(card.efficiency.promptTokens.growth, 20);
});
test('session-qualified event IDs deduplicate; projections and missing guests fail honestly', async () => {
  const episode = await fixture();
  episode.events.push(episode.events[1], {...episode.events[1], server_session:'restart'});
  episode.usage.push({timestamp:200,prompt_tokens:40});
  assert.equal(evaluateEpisode(episode).efficiency.llmRounds, 2);
  episode.expectedCoglets.push('missing');
  episode.initial.coglets[0] = {name:'worker',health:'projected',available:false};
  const card = evaluateEpisode(episode);
  assert.equal(card.status, 'fail');
  assert.deepEqual(card.reliability.cogletHealth.absent, ['missing']);
});
