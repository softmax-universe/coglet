// Deterministic AIDE 2 app simulator. All world results are explicitly synthetic test fixtures.
import { contract, validateContract, validateReceipt } from '../schema.mjs';
import { OPERATIONS } from '../adapter.mjs';
import { MinecraftRunner } from '../runner.mjs';
export const config = { app: 'craftmax-fixture', body: 'h_fixture', owner: 'p_owner', state: 'fixture_state', query: 'fixture_query', operations: Object.fromEntries(OPERATIONS.map(op => [op, `fixture_${op.slice(3)}`])) };
const pos = { x: 0, y: 64, z: 0 };
export const source = { x: 2, y: 64, z: 0 };
export const destination = { x: 10, y: 64, z: 0 };
const key = p => `${p.x},${p.y},${p.z}`;
export function expandSchema(schema, file) {
  if (!schema || typeof schema !== 'object') return schema;
  if (Array.isArray(schema)) return schema.map(s => expandSchema(s, file));
  if (schema.$ref) {
    const [ref, pointer = ''] = schema.$ref.split('#');
    const next = ref ? new URL(ref, `https://fixture/${file}`).pathname.slice(1) : file;
    let target = contract(next);
    for (const segment of pointer.split('/').slice(1)) target = target[segment];
    return expandSchema(target, next);
  }
  return Object.fromEntries(Object.entries(schema).filter(([k]) => !['$defs', '$id', '$schema'].includes(k)).map(([k, s]) => [k, expandSchema(s, file)]));
}
export class FixtureAide {
  constructor() {
    this.calls = [];
    this.beforeAct = null;
    this.failures = [];
    this.items = { 'minecraft:oak_log': 2, 'minecraft:dirt': 64 };
    this.blocks = new Map();
    for (let x = 3; x < 10; x++) this.blocks.set(`${x},64,0`, 'minecraft:oak_log');
    this.blocks.set(key(source), 'minecraft:chest');
    this.blocks.set(key(destination), 'minecraft:barrel');
    this.chests = new Map([[key(source), { 'minecraft:oak_log': 80 }], [key(destination), {}]]);
    this.position = { ...pos };
    this.seq = 0;
    this.bodyTask = null;
    this.reg = { apps: [{ app: { id: config.app }, connected: true, connections: 1, seen_at: 0,
      sensors: [
        { name: config.state, subscribe: { reports: 'state', min_interval_ms: 250 }, pull: { args: { type: 'object', required: ['body'], additionalProperties: false, properties: { body: { const: config.body } } } } },
        { name: config.query, pull: { args: expandSchema(contract('ops/mc.query.json'), 'ops/mc.query.json') } },
      ], actuators: OPERATIONS.map(op => ({ name: config.operations[op], args: expandSchema(contract(`ops/${op}.json`), `ops/${op}.json`) })), unchecked: [],
    }] };
  }
  inventory() {
    return Object.entries(this.items).flatMap(([item, count]) => { const out = []; for (let n = count; n > 0; n -= 64) out.push({ item, count: Math.min(n, 64) }); return out; });
  }
  seenBlocks() { return [...this.blocks].map(([k, block]) => { const [x, y, z] = k.split(',').map(Number); return { pos: { x, y, z }, block }; }); }
  state() {
    return { seq: ++this.seq, at: this.seq * 100, body: config.body, data: { pos: { ...this.position }, hp: 20, inventory: this.inventory(), owner: { online: true, pos: { x: 8, y: 64, z: 0 } }, near: this.seenBlocks(), scan: [], entities: [{ kind: 'minecraft:player', player: 'p_owner', pos: { x: 8, y: 64, z: 0 } }], task: this.bodyTask } };
  }
  async registry() { return structuredClone(this.reg); }
  async pull(name, payload, app) {
    this.calls.push({ method: 'pull', name, payload: structuredClone(payload), app });
    if (name === config.state) return this.state();
    validateContract(payload, 'ops/mc.query.json');
    const what = payload.args.what;
    const evidence = { what, ...(what === 'inventory' ? { inventory: this.inventory() } : what === 'nearest_blocks' ? { blocks: this.seenBlocks() } : what === 'entities' ? { entities: this.state().data.entities } : { clear: true }) };
    return validateReceipt({ status: 'done', code: 'queried', note: '', evidence }, 'mc.query');
  }
  result(op, code, evidence = {}, status = 'done') { return validateReceipt({ status, code, note: '', evidence }, op); }
  async act(name, payload, app) {
    const op = Object.keys(config.operations).find(op => config.operations[op] === name);
    validateContract(payload, `ops/${op}.json`);
    this.calls.push({ method: 'act', name, payload: structuredClone(payload), app });
    await this.beforeAct?.(name, payload);
    const failure = this.failures.shift();
    if (failure instanceof Error) throw failure;
    if (failure) return validateReceipt(failure, op);
    const a = payload.args;
    if (op === 'mc.goto') { this.position = a.player ? { x: 8, y: 64, z: 0 } : { x: a.x, y: a.y, z: a.z }; return this.result(op, 'arrived', { pos: this.position }); }
    if (op === 'mc.follow') return this.result(op, 'deadline_reached', { pos: this.position });
    if (op === 'mc.stop') return this.result(op, 'stopped', { cancelled: null });
    if (op === 'mc.collect') {
      const changed = this.seenBlocks().filter(b => b.block === a.block).slice(0, a.count).map(b => ({ pos: b.pos, from: a.block, to: 'minecraft:air' }));
      for (const change of changed) this.blocks.set(key(change.pos), 'minecraft:air');
      this.items[a.block] = (this.items[a.block] || 0) + changed.length;
      return this.result(op, 'collected', { changed, skipped: [], completed: changed.length });
    }
    if (op === 'mc.blueprint') {
      const changed = [];
      for (let x = 0; x < a.size.x; x++) for (let y = 0; y < a.size.y; y++) for (let z = 0; z < a.size.z; z++) {
        if (a.shape === 'hut' && x > 0 && y > 0 && z > 0 && x < a.size.x - 1 && y < a.size.y - 1 && z < a.size.z - 1) continue;
        const pos = { x: a.x + x, y: a.y + y, z: a.z + z };
        this.blocks.set(key(pos), a.block);
        changed.push({ pos, from: 'minecraft:air', to: a.block });
      }
      this.items[a.block] -= changed.length;
      return this.result(op, 'blueprint_built', { changed, skipped: [], completed: changed.length });
    }
    if (op === 'mc.take' || op === 'mc.store') {
      const chest = this.chests.get(key(a));
      if (!chest) return this.result(op, 'not_a_container', {}, 'rejected');
      const from = op === 'mc.take' ? chest : this.items, to = op === 'mc.take' ? this.items : chest;
      const count = Math.min(a.count, from[a.item] || 0, this.transferLimit ?? 64);
      if (!count) return this.result(op, 'no_item', {}, 'rejected');
      from[a.item] -= count; to[a.item] = (to[a.item] || 0) + count;
      return this.result(op, op === 'mc.take' ? 'taken' : 'stored', { item: a.item, count, held: this.items[a.item] ? { item: a.item, count: Math.min(64, this.items[a.item]) } : null });
    }
    throw new Error(`fixture has no handler for ${op}`);
  }
  async chat(text) { this.calls.push({ method: 'chat', text }); }
  subscribe(name, app, onState) {
    onState({ sensor: name, seq: 1, value: this.state() });
    return () => { this.subscriptionClosed = true; };
  }
}
export async function finish(skill, params = {}, io = new FixtureAide(), options = {}) {
  const runner = new MinecraftRunner({ io, config: structuredClone(config), task: { id: 'test', skill, params }, ...options });
  let result;
  for (let i = 0; i < 100; i++) { result = await runner.tick(); if (result.status !== 'running') return { result, runner, io }; }
  throw new Error(`fixture skill did not terminate: ${skill}`);
}
