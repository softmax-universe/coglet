#!/usr/bin/env node
import { open, readFile, rename, mkdir, unlink } from 'node:fs/promises';
import { resolve, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';
import { AideCLI } from './aide-cli.mjs';
import { MinecraftRunner } from './runner.mjs';
import { checkConfig, registration, capability, ALL_OPERATIONS } from './adapter.mjs';
import { checkTask, skills, loadPhraseIndex, reloadSynthesizedSkills, defaultSynthesizedDir } from './library.mjs';
import { advertisedOperations } from './capabilities.mjs';
import { classifyRequest } from './gap-classifier.mjs';
import { synthesizeSkill } from './synthesizer.mjs';
import { fileFactoryTicket, refreshFactoryTickets } from './factory-ticket.mjs';
import { skillRequest } from './skill-recall.js';
import { validateContract } from './schema.mjs';

async function readJSON(file, optional = false) {
  try {
    const text = await readFile(file, 'utf8');
    if (Buffer.byteLength(text) > 1024 * 1024) throw new Error('policy file exceeds 1 MiB');
    return JSON.parse(text);
  } catch (error) { if (optional && error.code === 'ENOENT') return null; throw error; }
}
export async function atomicJSON(file, value) {
  const temp = `${file}.tmp`;
  const handle = await open(temp, 'w', 0o600);
  try { await handle.writeFile(JSON.stringify(value)); await handle.sync(); } finally { await handle.close(); }
  await rename(temp, file);
  const dir = await open(resolve(file, '..'), 'r');
  try { await dir.sync(); } finally { await dir.close(); }
}
export function commandTask(command, config, registry) {
  if (!command) return null;
  if (command.text !== undefined) {
    const recalled = skillRequest(command.text, { requester: command.requester, owner: config.owner, ...(registry ? { registry, config } : {}) });
    if (!recalled) throw new Error('command is not an authorized, unambiguous skill phrase');
    return checkTask({ id: command.id, ...recalled });
  }
  return checkTask(command);
}
function authorizeRequest(command, config) {
  if (!command || typeof command.id !== 'string' || !/^[a-zA-Z0-9_-]{1,80}$/.test(command.id)) throw new Error('task requires a unique 1..80 character ID');
  if (command.text !== undefined) {
    if (command.requester !== config.owner || typeof command.text !== 'string' || !command.text.trim() || command.text.length > 240) throw new Error('request must be bounded text from configured owner');
    // Control/negative/conditional prose must never become a synthesized action.
    if (/\b(?:no|not|never|don't|stop|cancel|unless|if|without|or|avoid|refrain|skip|except|before|after)\b/i.test(command.text) || /[?"'“”`]/.test(command.text)) throw new Error('ambiguous or control request is not executable');
    for (const part of command.text.split(/\b(?:and|then)\b/i)) {
      const text = part.trim().replace(/^please\s+/i, '').replace(/[.!]+$/, '').replace(/\s+/g, ' ');
      if (!text) throw new Error('ambiguous or control request is not executable');
      const knownPrefix = loadPhraseIndex().some(({ phrase }) => text.toLowerCase() === phrase || text.toLowerCase().startsWith(`${phrase} `));
      if (knownPrefix && !skillRequest(text, { requester: command.requester, owner: config.owner })) throw new Error('malformed known-skill request is not executable');
    }
  } else checkTask(command);
  if (command.requiredOps !== undefined && (!Array.isArray(command.requiredOps) || command.requiredOps.some(op => typeof op !== 'string' || !/^mc\.[a-z][a-z0-9_]*$/.test(op)))) throw new Error('invalid requiredOps');
}
export async function runPolicy({ io, config, taskFile, dataDir, once = false, signal, provider, simulator, synthesizedDir = defaultSynthesizedDir, sink }) {
  checkConfig(config);
  await mkdir(dataDir, { recursive: true, mode: 0o700 });
  const tasksDir = join(dataDir, 'tasks');
  await mkdir(tasksDir, { recursive: true, mode: 0o700 });
  const lockPath = join(dataDir, 'policy.lock');
  // Never steal a stale lock automatically: a prior daemon may still own an act child.
  const lock = await open(lockPath, 'wx', 0o600);
  let stopSubscription;
  try {
    await lock.writeFile(String(process.pid));
    const currentFile = join(dataDir, 'current.json');
    let active = await readJSON(currentFile, true), runner = null, subscriptionError = null;
    if (active) {
      if (typeof active.id !== 'string' || !/^[a-zA-Z0-9_-]{1,80}$/.test(active.id)) throw new Error('invalid active-task pointer');
      const saved = await readJSON(join(tasksDir, `${active.id}.json`));
      if (['in_flight', 'outcome_unknown'].includes(saved.status)) throw new Error('outcome unknown: inspect checkpoint and reconcile body before clearing current.json');
      active.saved = saved;
    }
    const app = registration(await io.registry(config.app), config);
    capability(app, 'subscribe', config.state);
    let advertisedOps = advertisedOperations(await io.registry(config.app), config);
    // Loading a supported definition is not an execution grant. Classification
    // and the runner independently gate it against the live registration.
    await reloadSynthesizedSkills({ synthesizedDir, advertisedOps: ALL_OPERATIONS });
    const requestsFile = join(dataDir, 'requests.json'), ticketsFile = join(dataDir, 'pending-tickets.json');
    const identity = { app: config.app, body: config.body, owner: config.owner, operations: config.operations, state: config.state, query: config.query, survival: config.survival, capabilityMappings: config.factory?.capabilityMappings };
    const requests = await readJSON(requestsFile, true) ?? { identity, entries: {} };
    Object.setPrototypeOf(requests.entries, null);
    if (JSON.stringify(requests.identity) !== JSON.stringify(identity)) throw new Error('policy request identity changed');
    const ticketSink = sink ?? config.factory?.sink ?? { type: 'file', path: join(dataDir, 'factory-tickets.jsonl') };
    let latest = null;
    stopSubscription = io.subscribe(config.state, config.app, line => {
      if (line.sensor !== config.state || !Number.isSafeInteger(line.seq) || line.seq < 1 || !Object.hasOwn(line, 'value')) throw new Error('invalid state subscription line');
      validateContract(line.value, 'events/mc.state.json');
      if (line.value.body === config.body) latest = line.value;
      // Only newest retained, including seq resets. Every skill tick pulls state anew,
      // so gap/reconnect/dropped/coalescing cannot lead to replaying buffered old state.
    }, error => { subscriptionError = error; });
    while (!signal?.aborted) {
      if (subscriptionError) throw subscriptionError;
      advertisedOps = advertisedOperations(await io.registry(config.app), config);
      await refreshFactoryTickets({ stateFile: ticketsFile, advertisedOps, notify: ticket => io.chat(`Minecraft capability ready: ${ticket.missingOps.join(', ')} (ticket ${ticket.id}${ticket.url ? ` ${ticket.url}` : ''}). Ask again to use it.`) });
      const command = await readJSON(taskFile, !once);
      let task = null, entry = null;
      if (command) {
        authorizeRequest(command, config);
        entry = Object.hasOwn(requests.entries, command.id) ? requests.entries[command.id] : null;
        if (entry && JSON.stringify(entry.command) !== JSON.stringify(command)) throw new Error('task IDs are immutable; use a new ID');
        if (runner && runner.task.id !== command.id) {
          if (runner.state.status === 'running') { runner.state.status = 'superseded'; await runner.checkpoint(); }
          runner = null;
        }
        if (!runner && active?.id !== command.id && active?.saved?.status === 'running') {
          active.saved.status = 'superseded'; await atomicJSON(join(tasksDir, `${active.id}.json`), active.saved);
        }
        if (!entry) {
          const recalled = command.text === undefined ? checkTask(command) : skillRequest(command.text, { requester: command.requester, owner: config.owner });
          // Structured tasks already carry parameter-sensitive requirements. Do
          // not infer prose like "follow" for an explicit stop variant.
          const requiredOps = [...(command.requiredOps ?? []), ...(recalled?.skill === 'eat-when-hungry' && !advertisedOps.includes('mc.survival') ? ['mc.survival'] : [])];
          const gap = classifyRequest({ request: { ...(command.text === undefined ? {} : { text: command.text }), requiredOps }, recallResult: recalled, advertisedOps, skills });
          entry = { command, status: 'preparing', gap }; requests.entries[command.id] = entry;
          await atomicJSON(requestsFile, requests);
          if (gap.kind === 'matched') task = checkTask({ id: command.id, skill: gap.skillId, params: recalled.params });
          else if (gap.kind === 'missing_skill') {
            const result = await synthesizeSkill({ request: command, advertisedOps, provider, simulator, synthesizedDir });
            if (result.kind === 'synthesized') task = checkTask({ id: command.id, skill: result.skillId });
            else entry.gap = result;
          }
          if (task) { entry.status = 'ready'; entry.task = task; }
          else {
            entry.ticket = await fileFactoryTicket({ gap: entry.gap, request: command, worldSummary: latest ? { body: config.body, at: latest.at, pos: latest.data.pos } : { body: config.body }, advertisedOps, sink: ticketSink, stateFile: ticketsFile });
            entry.status = 'ticketed'; entry.notified = false;
          }
          await atomicJSON(requestsFile, requests);
        } else {
          if (entry.status === 'preparing') throw new Error('interrupted request preparation; reconcile before retry');
          task = entry.task ?? null;
        }
        if (entry.status === 'ticketed' && !entry.notified) {
          await io.chat(`Minecraft ${entry.gap.kind === 'missing_capability' ? `missing ${entry.gap.missingOps.join(', ')}` : 'synthesis failed'}: Factory ticket ${entry.ticket.id}${entry.ticket.url ? ` ${entry.ticket.url}` : ''}. I will notify you when the capability is ready.`);
          entry.notified = true; await atomicJSON(requestsFile, requests);
        }
        if (once && entry.status === 'ticketed') return { status: 'ticketed', gap: entry.gap, ticket: entry.ticket, done: false };
      }
      if (task && (!runner || runner.task.id !== task.id)) {
        if (runner?.state.status === 'running') { runner.state.status = 'superseded'; await runner.checkpoint(); }
        // A restart has no in-memory runner yet. Retire the previous owner's
        // running checkpoint before switching IDs, just as in a live switch.
        if (!runner && active?.id !== task.id && active?.saved?.status === 'running') {
          active.saved.status = 'superseded';
          await atomicJSON(join(tasksDir, `${active.id}.json`), active.saved);
        }
        const snapshotFile = join(tasksDir, `${task.id}.json`);
        const snapshot = await readJSON(snapshotFile, true);
        runner = new MinecraftRunner({ io, config, task, snapshot, save: state => atomicJSON(snapshotFile, state) });
        if (runner.result().unknown) throw new Error('outcome unknown: reconcile the existing task checkpoint');
        await runner.checkpoint(); // The active pointer must never name a missing checkpoint.
        await atomicJSON(currentFile, { id: task.id });
        active = { id: task.id };
      } else if (runner && task && JSON.stringify(task) !== JSON.stringify(runner.task)) throw new Error('task IDs are immutable; use a new ID');
      if (runner?.state.status === 'running') {
        const result = await runner.tick();
        if (result.status === 'outcome_unknown') throw new Error(result.error);
        if (result.done || result.failed) {
          console.log(JSON.stringify({ id: runner.task.id, ...result }));
          await io.chat(`Minecraft ${runner.task.skill}: ${result.done ? 'done' : result.failed}`);
        }
      }
      if (once && runner && runner.state.status !== 'running') return runner.result();
      if (once && !command && !runner) return { status: 'idle', done: false };
      latest = null; // bounded single-slot subscription state, never an unbounded event queue
      await sleep(config.intervalMs ?? 250);
    }
    return runner?.result() || { status: 'idle', done: false };
  } finally {
    stopSubscription?.();
    await lock.close();
    await unlink(lockPath);
  }
}
async function main() {
  const args = process.argv.slice(2), opts = {};
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--once') opts.once = true;
    else if (['--config', '--task', '--data'].includes(args[i]) && args[i + 1]) opts[args[i].slice(2)] = args[++i];
    else throw new Error('usage: policy.mjs --config FILE --task FILE --data DIRECTORY [--once]');
  }
  if (!opts.config || !opts.task || !opts.data) throw new Error('--config, --task and --data are required');
  const controller = new AbortController();
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => controller.abort());
  const result = await runPolicy({ io: new AideCLI(), config: await readJSON(resolve(opts.config)), taskFile: resolve(opts.task), dataDir: resolve(opts.data), once: opts.once, signal: controller.signal });
  if (result.failed || result.unknown) process.exitCode = 1;
}
if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) main().catch(error => { console.error(error.message); process.exitCode = 1; });
