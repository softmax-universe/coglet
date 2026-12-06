#!/usr/bin/env node
// Test-only executable: substitutes for aide, never talks to a server.
import { readFileSync, writeFileSync, appendFileSync } from 'node:fs';
import { FixtureAide } from './fixture.mjs';
import { SurvivalAide } from './survival-fixture.mjs';
const [verb, ...args] = process.argv.slice(2);
const io = process.env.MC_FIXTURE_SURVIVAL ? new SurvivalAide() : new FixtureAide();
const file = process.env.MC_FIXTURE_WORLD;
if (file) {
  try {
    const old = JSON.parse(readFileSync(file, 'utf8'));
    io.items = old.items; io.position = old.position;
    io.blocks = new Map(old.blocks); io.chests = new Map(old.chests); io.seq = old.seq;
    if (process.env.MC_FIXTURE_SURVIVAL) { io.food = old.food; io.hp = old.hp; io.mobs = old.mobs; }
  } catch (error) { if (error.code !== 'ENOENT') throw error; }
}
let text = '';
if (verb !== 'subscribe') for await (const chunk of process.stdin) text += chunk;
const payload = text ? JSON.parse(text) : undefined;
if (process.env.MC_FIXTURE_TRACE) appendFileSync(process.env.MC_FIXTURE_TRACE, JSON.stringify({ verb, args, payload }) + '\n');
let result;
if (verb === 'registry') result = await io.registry();
else if (verb === 'pull') result = await io.pull(args[0], payload, args[args.indexOf('--app') + 1]);
else if (verb === 'act') {
  if (process.env.MC_FIXTURE_CHECKPOINT) {
    const checkpoint = JSON.parse(readFileSync(process.env.MC_FIXTURE_CHECKPOINT, 'utf8'));
    if (checkpoint.status !== 'in_flight') throw new Error('test detected dispatch without durable intent');
  }
  if (process.env.MC_FIXTURE_ACT_ERROR) { console.error('timeout: simulated receipt loss'); process.exit(1); }
  result = await io.act(args[0], payload, args[args.indexOf('--app') + 1]);
} else if (verb === 'chat') { console.log('Sent.'); process.exit(0); }
else if (verb === 'subscribe') {
  console.log(JSON.stringify({ sensor: args[0], seq: 1, value: io.state() }));
  // Keep the pipe open until the tested policy stops it; intentionally no state queue.
  setInterval(() => {}, 1000);
  process.on('SIGTERM', () => process.exit(0));
} else throw new Error('unknown fake aide verb');
if (verb !== 'subscribe') {
  if (file) writeFileSync(file, JSON.stringify({ items: io.items, position: io.position, blocks: [...io.blocks], chests: [...io.chests], seq: io.seq, food: io.food, hp: io.hp, mobs: io.mobs }));
  console.log(JSON.stringify(result));
}