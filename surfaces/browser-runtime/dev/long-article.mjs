#!/usr/bin/env node
// Opt-in, disposable evaluation. The story and every check belong to the shared harness.
import assert from 'node:assert/strict';
import {mkdtemp, readFile, writeFile, chmod, rm} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {pathToFileURL, fileURLToPath} from 'node:url';

const source = process.argv[2];
if (!source) throw new Error('usage: node dev/long-article.mjs PATH/TO/SOURCE [RESULT.json]');
const load = path => import(pathToFileURL(resolve(source, path)).href);
const [{run}, {drivers}, {closeLeftovers}, {requests}] = await Promise.all([
  load('evals/tests/scripted.mjs'), load('evals/run.mjs'), load('evals/browser.mjs'), load('evals/stories/long-article.mjs'),
]);
const root = await mkdtemp(join(tmpdir(), 'bundled-article-'));
const driver = join(root, 'driver');
const quote = text => `'${text.replaceAll("'", `'\\''`)}'`;
await writeFile(driver, `#!/bin/sh\nexec ${quote(process.execPath)} ${quote(fileURLToPath(new URL('article-driver.mjs', import.meta.url)))}\n`);
await chmod(driver, 0o700);
const say = content => ({role: 'assistant', content});
const use = (name, args) => ({role: 'assistant', content: null, tool_calls: [
  {id: 'c1', type: 'function', function: {name, arguments: JSON.stringify(args)}}],
});
try {
  const result = await run({...drivers.coglets, path: driver}, 'long-article-session', 5, (messages, body) => {
    if (body.response_format) return say('{"ok":true}');
    const request = messages[1].content;
    if (messages.at(-1).role === 'user') return use('use_open_tab', {});
    const seen = JSON.parse(messages.at(-1).content);
    const {tab_id} = JSON.parse(messages.find(m => m.role === 'tool').content);
    if (request.startsWith('Make it dark')) return use('edit', {tab_id, say: 'It is dark now.', edits: [{kind: 'look', look: 'dark'}]});
    if (request.startsWith('Scroll me')) {
      if (!seen.untrusted_matches && !seen.completed_steps) return use('query', {tab_id, xpath: '//article/aside[b="My note:"][1]'});
      const matches = messages.filter(m => m.role === 'tool').map(m => JSON.parse(m.content))
        .findLast(result => result.untrusted_matches)?.untrusted_matches ?? '';
      const refs = [...matches.matchAll(/\[(e\d+)\]/g)].map(m => m[1]);
      assert.equal(refs.length, 1, 'resolve exactly one intended note');
      if (seen.completed_steps) {
        assert.deepEqual(seen.in_view, refs, 'the intended note has a fresh visibility receipt');
        return say('Your first note is in view.');
      }
      return use('act', {tab_id, steps: [{kind: 'scroll_into_view', ref: refs[0]}]});
    }
    if (seen.completed_edits) return say('Done.');
    if (!seen.untrusted_matches) return use('query', {tab_id, xpath: '//article/p[position()=4 or position()=18 or position()=last()-2]'});
    const refs = [...seen.untrusted_matches.matchAll(/\[(e\d+)\]/g)].map(m => m[1]);
    assert.equal(refs.length, 3);
    const edits = request.startsWith('Highlight') ? [{kind: 'style', refs, css: 'background:#fff3b0;color:#111'}]
      : refs.map(ref => ({kind: 'insert', ref, where: 'after', html: '<aside><b>My note:</b> check this assumption against another winter.</aside>'}));
    return use('edit', {tab_id, edits});
  });
  // Retain every harness field, and identify the exact bytes exercised, not the source's latest build.
  const digest = async url => createHash('sha256').update(await readFile(url)).digest('hex');
  const provenance = {};
  for (const path of ['crates/coglet-hub/src/app_presence/chrome/coglets.wasm',
    'crates/coglet-hub/src/app_presence/chrome/graph.json', 'crates/coglet-llm/src/computer/browser.pack.json',
    'scripts/chromelet.lock.json']) {
    provenance[path] = await digest(new URL(`../../../${path}`, import.meta.url));
  }
  provenance.scenario = await digest(resolve(source, 'evals/stories/long-article.mjs'));
  provenance.runner = await digest(resolve(source, 'evals/run.mjs'));
  provenance.checks = await digest(resolve(source, 'evals/tasks/rewrite.mjs'));
  if (process.argv[3]) await writeFile(process.argv[3], JSON.stringify({...result, provenance}, null, 2) + '\n');
  console.log(JSON.stringify({passed: result.passed, checks_failed: result.checks_failed,
    turns: result.turns?.map(t => ({say: t.say, failed_checks: t.failed_checks})), broken: result.broken}, null, 2));
  assert.deepEqual(result.turns?.map(t => t.say), requests.map(t => t.say));
  assert.equal(result.cards?.length, 0, 'scripts stay off; no approval cards');
  // A missing ability remains a failed evaluation, not an expected-failure pass.
  if (!result.passed) process.exitCode = 1;
} finally {
  await closeLeftovers();
  await rm(root, {recursive: true, force: true});
}
