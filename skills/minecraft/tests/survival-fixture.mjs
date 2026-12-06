// Synthetic survival profile. This is not a live CraftMax connector fixture.
import { FixtureAide, config as minimalConfig } from './fixture.mjs';
import { OPTIONAL_OPERATIONS, optionalPayload, survivalStateSchema } from '../survival-contract.mjs';
import { validate } from '../schema.mjs';
export const fullConfig = { ...structuredClone(minimalConfig), survival: 'fixture_survival', operations: { ...minimalConfig.operations, ...Object.fromEntries(OPTIONAL_OPERATIONS.map(op => [op, `fixture_${op.slice(3)}`])) } };
export class SurvivalAide extends FixtureAide {
  constructor() {
    super(); this.food = 10; this.hp = 20; this.mobs = []; this.planted = 0;
    this.items = { 'minecraft:oak_log': 16, 'minecraft:oak_planks': 16, 'minecraft:stick': 16, 'minecraft:crafting_table': 1, 'minecraft:torch': 32, 'minecraft:bread': 8, 'minecraft:cobblestone': 64 };
    this.blocks = new Map();
    for (let i = 0; i < 16; i++) {
      this.blocks.set(`${4+i},64,0`, 'minecraft:stone');
      this.blocks.set(`${4+i},64,2`, 'minecraft:iron_ore');
      this.blocks.set(`${4+i},64,4`, 'minecraft:diamond_ore');
    }
    this.reg.apps[0].kind = 'player';
    this.reg.apps[0].sensors.push({ name: fullConfig.survival, pull: { args: { type: 'object', required: ['body'], additionalProperties: false, properties: { body: { const: fullConfig.body } } } } });
    for (const op of OPTIONAL_OPERATIONS) this.reg.apps[0].actuators.push({ name: fullConfig.operations[op], args: inline(optionalPayload(op)) });
  }
  state() { const s = super.state(); s.data.hp = this.hp; s.data.entities.push(...structuredClone(this.mobs)); return s; }
  async pull(name, payload, app) {
    if (name === fullConfig.survival) {
      this.calls.push({ method: 'pull', name, payload, app });
      return { body: fullConfig.body, food: this.food, daylight: false, sky: 15, light: 10 };
    }
    return super.pull(name, payload, app);
  }
  async act(name, payload, app) {
    const op = Object.keys(fullConfig.operations).find(op => fullConfig.operations[op] === name);
    if (!OPTIONAL_OPERATIONS.includes(op)) {
      if (op === 'mc.collect') {
        const before = this.items[payload.args.block] || 0, r = await super.act(name, payload, app);
        const drop = { 'minecraft:stone': 'minecraft:cobblestone', 'minecraft:iron_ore': 'minecraft:raw_iron', 'minecraft:diamond_ore': 'minecraft:diamond' }[payload.args.block];
        if (drop) { const n = (this.items[payload.args.block] || 0) - before; this.items[payload.args.block] = before; this.items[drop] = (this.items[drop] || 0) + n; }
        return r;
      }
      if (op === 'mc.place') {
        this.calls.push({ method: 'act', name, payload, app });
        const failure = this.failures.shift(); if (failure instanceof Error) throw failure; if (failure) return failure;
        const a = payload.args, k = `${a.x},${a.y},${a.z}`, from = this.blocks.get(k);
        if (from !== 'minecraft:air' || !this.items[a.block]) return { status: 'rejected', code: 'occupied', note: '', evidence: {} };
        this.blocks.set(k, a.block); this.items[a.block]--;
        return { status: 'done', code: 'placed', note: '', evidence: { changed: [{ pos: { x: a.x, y: a.y, z: a.z }, from, to: a.block }], held: this.items[a.block] ? { item: a.block, count: Math.min(64, this.items[a.block]) } : null } };
      }
      return super.act(name, payload, app);
    }
    validate(payload, inline(optionalPayload(op)));
    this.calls.push({ method: 'act', name, payload: structuredClone(payload), app });
    await this.beforeAct?.(name, payload);
    const failure = this.failures.shift(); if (failure instanceof Error) throw failure; if (failure) return failure;
    const a = payload.args, evidence = {};
    if (op === 'mc.craft') {
      const planks = Object.keys(this.items).find(k => /^minecraft:[a-z_]+_planks$/.test(k) && this.items[k] > 0) || 'minecraft:oak_planks';
      const costs = { 'minecraft:stick': { [planks]: 2 }, 'minecraft:crafting_table': { [planks]: 4 } };
      const tool = /^minecraft:(wooden|stone|iron|diamond)_(pickaxe|axe|sword|shovel|hoe)$/.exec(a.item);
      let cost = costs[a.item];
      if (tool) { const mat = { wooden: planks, stone: 'minecraft:cobblestone', iron: 'minecraft:iron_ingot', diamond: 'minecraft:diamond' }[tool[1]]; cost = { [mat]: { pickaxe: 3, axe: 3, sword: 2, shovel: 1, hoe: 2 }[tool[2]], 'minecraft:stick': tool[2] === 'sword' ? 1 : 2 }; }
      const species = /^minecraft:(oak|spruce|birch|jungle|acacia|dark_oak|mangrove|cherry|pale_oak|crimson|warped)_planks$/.exec(a.item)?.[1];
      if (species) {
        const log = Object.keys(this.items).find(k => new RegExp(`^minecraft:(stripped_)?${species}_(log|stem)$`).test(k) && this.items[k] > 0);
        cost = { [log || `minecraft:${species}_log`]: 1 };
      }
      if (!cost) return { status: 'rejected', code: 'unsupported', note: 'fixture has no such recipe', evidence: {} };
      if (Object.entries(cost).some(([k,n]) => (this.items[k] || 0) < n)) return { status: 'rejected', code: 'missing_materials', note: 'fixture recipe shortage', evidence: {} };
      for (const [k,n] of Object.entries(cost)) this.items[k] -= n;
      this.items[a.item] = (this.items[a.item] || 0) + a.count; Object.assign(evidence, { item: a.item, count: a.count });
    } else if (op === 'mc.smelt') {
      const item = a.item === 'minecraft:raw_iron' ? 'minecraft:iron_ingot' : a.item === 'minecraft:potato' ? 'minecraft:baked_potato' : a.item.replace('minecraft:', 'minecraft:cooked_');
      if ((this.items[a.item] || 0) < a.count) return { status: 'rejected', code: 'missing_materials', note: '', evidence: {} };
      this.items[a.item] -= a.count; this.items[item] = (this.items[item] || 0) + a.count; Object.assign(evidence, { item, count: a.count });
    } else if (op === 'mc.harvest') { this.items[a.crop] = (this.items[a.crop] || 0) + a.count; Object.assign(evidence, { item: a.crop, count: a.count }); }
    else if (op === 'mc.till_sow') { this.items[a.seed]--; this.planted++; this.blocks.set(`${a.x},${a.y},${a.z}`, 'minecraft:farmland'); this.blocks.set(`${a.x},${a.y+1},${a.z}`, 'minecraft:wheat'); Object.assign(evidence, { item: a.seed, count: 1, pos: { x: a.x, y: a.y, z: a.z } }); }
    else if (op === 'mc.eat') { this.items[a.item]--; this.food = Math.min(20, this.food + 6); Object.assign(evidence, { item: a.item, count: 1 }); }
    else if (op === 'mc.torch') { this.items['minecraft:torch']--; evidence.pos = { x: a.x, y: a.y, z: a.z }; }
    else if (op === 'mc.attack') { this.mobs = this.mobs.filter(e => e.kind !== a.mob); evidence.mob = a.mob; }
    else if (op === 'mc.explore') { if (a.goal === 'descend') this.position.y = Math.max(a.y, this.position.y - a.distance); else this.position.x += a.distance; evidence.pos = { ...this.position }; }
    else if (op === 'mc.sleep') { this.slept = true; evidence.pos = { x: a.x, y: a.y, z: a.z }; }
    return { status: 'done', code: op.slice(3), note: '', evidence };
  }
}
function inline(s) {
  if (!s || typeof s !== 'object') return s;
  if (Array.isArray(s)) return s.map(inline);
  if (s.$ref) throw new Error('optional fixture schema must be inline');
  return Object.fromEntries(Object.entries(s).map(([k,v]) => [k, inline(v)]));
}
