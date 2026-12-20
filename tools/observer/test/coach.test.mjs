import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, writeFile, mkdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { analyze, coach, readLedger } from '../coach.mjs';
import { evaluateEpisode } from '../scorecard.mjs';
const fixture = async (name='failing') => evaluateEpisode(JSON.parse(await readFile(new URL(`./fixtures/${name}.json`,import.meta.url))));
test('generic proposals cluster frequency by episode, not event count', async () => {
  const card = await fixture();
  card.defects.push(card.defects[0]);
  const next = structuredClone(card); next.episode.runId = 'run-2';
  const result = analyze([card,next]);
  assert.equal(result.proposals.length,3);
  for (const p of result.proposals) {
    assert.equal(p.card.metadata.observer_coach.frequency,2);
    assert.equal(p.card.lane,'coglet');
    assert.match(p.card.body,/Required invariant/);
    assert.ok(!p.card.body.includes('fixture error'));
  }
  assert.equal(analyze([await fixture('passing')]).proposals.length,0);
  assert.throws(() => analyze([card,card]), /duplicate episode/);
});
test('append-only ledger suppresses repeated defects, preserving history and lane scope', async t => {
  const dir = await mkdtemp(join(tmpdir(),'coach-'));
  t.after(() => rm(dir,{recursive:true,force:true}));
  const card = await fixture();
  const first = await coach([card],{ledgerDir:dir});
  const bytes = await readFile(first.ledgerPath,'utf8');
  const second = await coach([card],{ledgerDir:dir});
  assert.equal(second.proposals.length,0);
  assert.equal(second.duplicates.length,3);
  assert.equal(await readFile(first.ledgerPath,'utf8'),bytes);
  assert.equal((await readLedger(dir)).length,2);
  const other = await coach([card],{ledgerDir:dir,lane:'other'});
  assert.equal(other.proposals.length,3);
  const pass = await coach([await fixture('passing')],{ledgerDir:dir});
  assert.equal(pass.proposals.length,0);
  assert.equal((await coach([card],{ledgerDir:dir})).proposals.length,0);
});
test('dry run and inventory dedup; invalid ledgers and writer collisions fail closed', async t => {
  const dir = await mkdtemp(join(tmpdir(),'coach-'));
  t.after(() => rm(dir,{recursive:true,force:true}));
  const card = await fixture(), proposed = analyze([card]).proposals;
  const existing = proposed.map(p => p.card);
  assert.equal(analyze([card],[],{existing}).proposals.length,0);
  await coach([card],{ledgerDir:dir,dryRun:true});
  assert.deepEqual(await readdir(dir),[]);
  await mkdir(join(dir,'.writer-lock'));
  await assert.rejects(coach([card],{ledgerDir:dir}), /writer busy/);
  await rm(join(dir,'.writer-lock'),{recursive:true});
  await writeFile(join(dir,'bad.json'),'{}');
  await assert.rejects(coach([card],{ledgerDir:dir}), /invalid curriculum/);
  assert.deepEqual(await readdir(dir),['bad.json']);
});
test('incomplete observation creates an evidence fix, never a passing curriculum result', async () => {
  const card = evaluateEpisode({version:1,id:'empty',events:[]});
  const result = analyze([card]);
  assert.equal(result.episodes[0].status,'incomplete');
  assert.equal(result.proposals[0].card.metadata.observer_coach.rootCause,'missing-evidence');
});
