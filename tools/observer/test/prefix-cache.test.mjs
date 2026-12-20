import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile, writeFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { evaluateEpisode } from '../scorecard.mjs';
import { MAX_USAGE_ROWS } from '../../prefix-cache/diagnostics.mjs';
const fixture = JSON.parse(await readFile(new URL('./fixtures/passing.json', import.meta.url)));
const a = 'a'.repeat(64), b = 'b'.repeat(64);
const row = (timestamp, extra = {}) => ({ timestamp, prompt_tokens: 100,
  call_id: `call-${timestamp}`, provider: 'provider', route: 'fast', coglet: 'one',
  prefix_digest: a, kit_digest: a, ...extra });
function episode(rows) {
  const e = structuredClone(fixture);
  e.usage = rows;
  e.events = e.events.filter(e => e.type !== 'bus').concat(rows.map((_, i) =>
    ({ id: `round-${i}`, type: 'llm.complete', data: { ms: 10, ok: true } })));
  return e;
}
const diagnostics = rows => evaluateEpisode(episode(rows)).efficiency.prefixCache;

test('provider measured tokens use measured denominator; absent is not measured zero', () => {
  const d = diagnostics([row(1, { cached_tokens: 50 }), row(2), row(3, { cached_tokens: 0 })]);
  assert.deepEqual(d.routes, [{ provider: 'provider', route: 'fast', calls: 3, promptSamples: 3,
    promptTokens: 300, promptTotalExact: true, measuredCalls: 2, measuredPromptTokens: 200, cachedTokens: 50,
    tokenCoverage: .25, measurementCoverage: 2 / 3 }]);
  assert.equal(diagnostics([row(1)]).routes[0].cachedTokens, null);
  assert.equal(diagnostics([row(1)]).routes[0].tokenCoverage, null);
  assert.equal(diagnostics([row(1, { cached_tokens: 0 })]).routes[0].tokenCoverage, 0);
  assert.equal(diagnostics([row(1, { cached_tokens: 0, prompt_tokens: 0 })]).routes[0].tokenCoverage, null);
});

test('churn compares consecutive calls within provider/route/coglet, not interleaved neighbors', () => {
  const d = diagnostics([row(6, { prefix_digest: b }), row(1),
    row(2, { coglet: 'two', prefix_digest: b }), row(3, { route: 'slow', kit_digest: b }),
    row(4, { provider: 'other', prefix_digest: b }), row(5), row(7, { kit_digest: b })]);
  const c = d.coglets.find(c => c.provider === 'provider' && c.route === 'fast' && c.coglet === 'one');
  assert.deepEqual(c.prefix, { comparisons: 3, changes: 2 });
  assert.deepEqual(c.kit, { comparisons: 3, changes: 1 });
  for (const other of d.coglets.filter(c => c !== d.coglets[0])) {
    if (other.calls === 1) assert.equal(other.prefix.comparisons, 0);
  }
  assert.equal(d.routes.every(r => r.cachedTokens === null), true); // equality is not a cache hit
});

test('missing digests break chains independently; unknown identities never compare; clip bounds', () => {
  const noPrefix = row(2); delete noPrefix.prefix_digest;
  const rows = [row(-1, { prefix_digest: b }), row(1), noPrefix, row(3, { prefix_digest: b }),
    row(1001, { kit_digest: b })];
  const c = diagnostics(rows).coglets[0];
  assert.deepEqual(c.prefix, { comparisons: 0, changes: 0 });
  assert.deepEqual(c.kit, { comparisons: 2, changes: 0 });
  const unknown = row(1); delete unknown.route;
  assert.equal(diagnostics([unknown]).coglets.length, 0);
});

test('optional diagnostics never change core pass/fail or missing requirements', () => {
  assert.equal(evaluateEpisode(fixture).status, 'pass');
  assert.equal(evaluateEpisode(episode([row(1)])).status, 'pass');
  const e = episode([row(1)]); e.ui.checked = false;
  assert.equal(evaluateEpisode(e).status, 'incomplete');
  e.events.push({ type: 'error' });
  assert.equal(evaluateEpisode(e).status, 'fail');
});

test('invalid optional counts, identifiers, digests, duplicate calls and budgets refuse', () => {
  for (const cached_tokens of [-1, 101, .5, '0', null, Infinity, NaN, Number.MAX_SAFE_INTEGER + 1])
    assert.throws(() => diagnostics([row(1, { cached_tokens })]), /cached_tokens/);
  for (const prompt_tokens of [-1, .5, null, '100'])
    assert.throws(() => diagnostics([row(1, { cached_tokens: 0, prompt_tokens })]), /cached_tokens/);
  for (const [key, value] of [['route', 'x'.repeat(129)], ['coglet', null], ['call_id', 'line\nbreak'],
    ['provider', ''], ['prefix_digest', 'prompt text'], ['kit_digest', 'A'.repeat(64)]])
    assert.throws(() => diagnostics([row(1, { [key]: value })]), new RegExp(key));
  assert.throws(() => diagnostics([row(1), row(1)]), /duplicate/);
  assert.throws(() => diagnostics(Array(MAX_USAGE_ROWS + 1).fill({})), /budget/);
  assert.throws(() => diagnostics([row(1, { prompt_tokens: Number.MAX_SAFE_INTEGER, cached_tokens: 0 }),
    row(2, { cached_tokens: 0 })]), /safe integer/);
});

test('tied timestamps break both adjacent boundaries independent of input order', () => {
  const x = row(2, { call_id: 'x' }), y = row(2, { call_id: 'y', prefix_digest: b });
  for (const middle of [[x, y], [y, x]]) {
    const c = diagnostics([row(1), ...middle, row(3, { prefix_digest: b }),
      row(4, { prefix_digest: b })]).coglets[0];
    assert.deepEqual(c.prefix, { comparisons: 1, changes: 0 });
    assert.deepEqual(c.kit, { comparisons: 1, changes: 0 });
  }
});

test('legacy unsafe aggregate remains passing with an explicitly unknown optional total', () => {
  const e = episode([{ timestamp: 1, prompt_tokens: Number.MAX_SAFE_INTEGER },
    { timestamp: 2, prompt_tokens: 20 }]);
  const card = evaluateEpisode(e);
  assert.equal(card.status, 'pass');
  assert.equal(card.efficiency.prefixCache.routes[0].promptTokens, null);
  assert.equal(card.efficiency.prefixCache.routes[0].promptTotalExact, false);
  assert.equal(card.efficiency.prefixCache.routes[0].promptSamples, 2);
});

test('offline CLI writes JSON and Markdown with measured coverage, churn and no prompt content', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'prefix-cache-'));
  try {
    const input = join(dir, 'input.json'), out = join(dir, 'out');
    await writeFile(input, JSON.stringify(episode([row(1, { cached_tokens: 40 }), row(2, { kit_digest: b })])));
    const result = spawnSync(process.execPath, ['tools/observer/observer.mjs', '--episode', input, '--out', out], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    const json = JSON.parse(await readFile(join(out, 'scorecard.json'), 'utf8'));
    const md = await readFile(join(out, 'scorecard.md'), 'utf8');
    assert.equal(json.efficiency.prefixCache.routes[0].tokenCoverage, .4);
    assert.equal(json.efficiency.prefixCache.coglets[0].kit.changes, 1);
    assert.ok(md.includes(JSON.stringify(json.efficiency.prefixCache)));
    assert.ok(!JSON.stringify(json.efficiency.prefixCache).includes(a));
    await writeFile(input, JSON.stringify(episode([row(1, { cached_tokens: -1 })])));
    const bad = spawnSync(process.execPath, ['tools/observer/observer.mjs', '--episode', input, '--out', join(dir, 'bad')], { encoding: 'utf8' });
    assert.equal(bad.status, 1);
    assert.match(bad.stderr, /cached_tokens/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});
