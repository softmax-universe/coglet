#!/usr/bin/env node
// Analyze locally; emit card payloads, never call a model or mutate a Kanban service.
import { createHash, randomUUID } from 'node:crypto';
import { mkdir, readFile, readdir, writeFile, rmdir } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { SCHEMA } from './scorecard.mjs';

const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex');
const weights = { critical: 4, high: 3, medium: 2, low: 1 };
const label = (value, name) => {
  if (typeof value !== 'string' || !/^[a-zA-Z0-9][a-zA-Z0-9_.:/-]{0,127}$/.test(value)) throw Error(`invalid ${name}`);
  return value;
};
export function analyze(scorecards, ledger = [], { lane = 'coglet', existing = [] } = {}) {
  label(lane, 'lane');
  const clusters = new Map(), seen = new Set();
  for (const card of scorecards) {
    if (card?.version !== 1 || card.schema !== SCHEMA || !Array.isArray(card.defects)
      || !['pass', 'fail', 'incomplete'].includes(card.status) || card.passed !== (card.status === 'pass')
      || (card.passed && card.defects.length)) throw Error('invalid observer scorecard');
    const id = label(card.episode?.id, 'episode.id');
    const runId = label(card.episode?.runId ?? id, 'runId');
    const identity = JSON.stringify([runId, id]);
    if (seen.has(identity)) throw Error(`duplicate episode ${identity}`);
    seen.add(identity);
    const evidenceDigest = hash(card);
    const defects = [...card.defects];
    if (card.status === 'incomplete') defects.push({code:'missing-evidence',category:'observation',severity:'medium'});
    for (const defect of defects) {
      const code = label(defect.code, 'defect.code'), category = label(defect.category ?? 'reliability', 'category');
      const rootCause = label(defect.rootCause ?? code, 'rootCause');
      const severity = defect.severity ?? 'medium';
      if (!Object.hasOwn(weights, severity)) throw Error('invalid defect severity');
      const key = hash([lane, category, rootCause]);
      let cluster = clusters.get(key);
      if (!cluster) {
        cluster = { key, category, rootCause, severity, codes: [], cases: [] };
        clusters.set(key, cluster);
      }
      if (weights[severity] > weights[cluster.severity]) cluster.severity = severity;
      if (!cluster.codes.includes(code)) cluster.codes.push(code);
      if (!cluster.cases.some(c => c.id === id && c.runId === runId))
        cluster.cases.push({ id, runId, evidenceDigest, mode: card.mode ?? 'unknown' });
    }
  }
  const known = new Set(ledger.filter(row => row.lane === lane).flatMap(row => row.proposals.map(p => p.key)));
  for (const item of existing) {
    if (item.lane === lane && item.metadata?.observer_coach?.key) known.add(item.metadata.observer_coach.key);
  }
  const ranked = [...clusters.values()].map(c => ({...c, codes: c.codes.sort(), frequency: c.cases.length,
    rank: weights[c.severity] * c.cases.length})).sort((a,b) => b.rank - a.rank || a.key.localeCompare(b.key));
  const proposals = ranked.filter(c => !known.has(c.key)).map(c => ({ key: c.key, card: {
    lane, title: `Observer: fix ${c.rootCause} (${c.severity}, ${c.frequency} episodes)`,
    status: 'ready', created_by: 'observer-coach', priority: 500 + weights[c.severity] * 10,
    idempotency_key: `observer-coach:${c.key}`,
    metadata: { role: 'builder', card_kind: 'code', observer_coach: c },
    body: `Observed defect codes: ${c.codes.join(', ')}. Root-cause hypothesis: ${c.rootCause}.\n\n`
      + `Episode references (private trace/UI/prompt content omitted):\n${JSON.stringify(c.cases, null, 2)}\n\n`
      + 'Suggested mechanism: retrieve the private scorecards by episode/run ID, replay the failing assertion, '
      + 'fix its producer, and rerun the observer at the fixed SHA.\n\n'
      + 'Required invariant: a permanent regression fails before the fix and passes afterward; preserve independent '
      + 'controls and authorization gates. Fixture-only results do not establish live or native success. '
      + 'Missing evidence is not a pass. Append the new scorecard result to the curriculum ledger.',
  } }));
  return { version: 1, lane, proposals, duplicates: ranked.filter(c => known.has(c.key)).map(c => c.key),
    episodes: scorecards.map(c => ({ ...c.episode, status: c.status, evidenceDigest: hash(c) })) };
}

function validateLedger(row) {
  if (row?.version !== 1 || !Array.isArray(row.proposals) || typeof row.lane !== 'string'
    || row.proposals.some(p => !/^[a-f0-9]{64}$/.test(p.key))) throw Error('invalid curriculum ledger record');
  return row;
}
export async function readLedger(directory) {
  let names;
  try { names = await readdir(directory); } catch (error) { if (error.code === 'ENOENT') return []; throw error; }
  return Promise.all(names.filter(n => n.endsWith('.json')).sort().map(async name =>
    validateLedger(JSON.parse(await readFile(join(directory, name), 'utf8')))));
}

export async function appendLedger(record, directory) {
  validateLedger(record);
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const path = join(directory, `${Date.now()}-${randomUUID()}.json`);
  await writeFile(path, JSON.stringify(record, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
  return path;
}

// A single-writer transaction covers read/dedup/append. Crashes leave a visible lock;
// do not erase it blindly, since its owner may still be running.
export async function coach(scorecards, { ledgerDir, lane = 'coglet', existing = [], dryRun = false } = {}) {
  if (!ledgerDir) throw Error('ledgerDir is required');
  await mkdir(ledgerDir, { recursive: true, mode: 0o700 });
  const lock = join(ledgerDir, '.writer-lock');
  try { await mkdir(lock); } catch (error) {
    if (error.code === 'EEXIST') throw Error('curriculum ledger writer busy; inspect lock owner before recovery');
    throw error;
  }
  try {
    const result = analyze(scorecards, await readLedger(ledgerDir), { lane, existing });
    const record = { ...result, at: new Date().toISOString() };
    const ledgerPath = dryRun ? null : await appendLedger(record, ledgerDir);
    return { ...result, ledgerPath };
  } finally { await rmdir(lock); }
}

export async function main(args = process.argv.slice(2)) {
  const { values } = parseArgs({ args, options: {
    scorecard: {type:'string',multiple:true}, 'ledger-dir': {type:'string'},
    lane: {type:'string',default:'coglet'}, existing: {type:'string'}, 'dry-run': {type:'boolean'}, help: {type:'boolean'},
  } });
  if (values.help) {
    console.log('coach.mjs --scorecard card.json [--scorecard more.json] --ledger-dir dir [--lane coglet] [--existing cards.json] [--dry-run]');
    return;
  }
  if (!values.scorecard?.length || !values['ledger-dir']) throw Error('--scorecard and --ledger-dir are required');
  const cards = await Promise.all(values.scorecard.map(async path => JSON.parse(await readFile(path, 'utf8'))));
  const existing = values.existing ? JSON.parse(await readFile(values.existing, 'utf8')) : [];
  if (!Array.isArray(existing)) throw Error('--existing must be an array');
  console.log(JSON.stringify(await coach(cards, {ledgerDir:values['ledger-dir'],lane:values.lane,
    existing,dryRun:values['dry-run']}), null, 2));
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href)
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
