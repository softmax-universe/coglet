import { readFileSync } from 'node:fs';
import { contract, validate } from './schema.mjs';
import { policy as shelter } from './build-shelter.js';
import { policy as wood } from './gather-wood.js';
import { policy as go } from './go-to.js';
import { policy as follow } from './follow-friend.js';
import { policy as unstick } from './unstick.js';
import { policy as stash } from './scout-stash.js';
import { policy as haul } from './haul.js';
import { policy as tools } from './craft-tools.js';
import { policy as stone } from './mine-stone.js';
import { policy as iron } from './mine-iron.js';
import { policy as down } from './mine-down-safely.js';
import { policy as delve } from './delve.js';
import { policy as tree } from './tech-tree.js';
import { policy as night } from './prepare-for-night.js';
import { policy as eat } from './eat-when-hungry.js';
import { policy as food } from './get-food.js';
import { policy as fight } from './fight-hostile.js';
import { policy as flee } from './flee-and-return.js';
import { policy as guard } from './guard-friend.js';
import { policy as seal } from './seal_lava.js';
const defs = contract('defs.json').$defs;
const int = (minimum, maximum) => ({ type: 'integer', minimum, maximum });
const pos = defs.pos;
const count = int(1, 4096);
const object = properties => ({ type: 'object', additionalProperties: false, properties });
export const skills = Object.freeze({
  'build-shelter': { policy: shelter, params: object({ blueprint: { enum: ['floor', 'wall', 'hut', 'pillar'] }, size: int(1, 16), x: pos.properties.x, y: pos.properties.y, z: pos.properties.z, block: defs.resource_id, light: { type: 'boolean' } }) },
  'gather-wood': { policy: wood, params: object({ count: int(1, 64), total: int(1, 64) }) },
  'go-to': { policy: go, params: object({ x: pos.properties.x, y: pos.properties.y, z: pos.properties.z, player: defs.player_id, r: int(1, 8), timeout: int(1, 60), gentle: { type: 'boolean' } }) },
  'follow-friend': { policy: follow, params: object({ player: defs.player_id, r: int(2, 8), seconds: int(1, 3600), stop: { type: 'boolean' } }) },
  unstick: { policy: unstick, params: object({}) },
  'scout-stash': { policy: stash, params: object({ mode: { enum: ['stash', 'fetch'] }, item: defs.resource_id, count, chest: pos }) },
  haul: { policy: haul, params: object({ source: pos, destination: pos, item: defs.resource_id, count }) },
  'craft-tools': { policy: tools, params: object({ tier: { enum: ['wooden', 'stone', 'iron', 'diamond'] }, kinds: { type: 'array', minItems: 1, maxItems: 5, items: { enum: ['pickaxe', 'axe', 'sword', 'shovel', 'hoe'] } } }) },
  'mine-stone': { policy: stone, params: object({ count: int(1, 256), total: int(1, 256) }) },
  'mine-iron': { policy: iron, params: object({ count: int(1, 32), total: int(1, 32), smelt: { type: 'boolean' } }) },
  'mine-down-safely': { policy: down, params: object({ y: pos.properties.y }) },
  delve: { policy: delve, params: object({ goal: { enum: ['diamond', 'diamond_pickaxe'] }, count: int(1, 8) }) },
  'tech-tree': { policy: tree, params: object({ goal: { enum: ['wooden_pickaxe', 'stone_pickaxe', 'iron_pickaxe', 'diamond_pickaxe', 'diamond'] }, count: int(1, 8) }) },
  'prepare-for-night': { policy: night, params: object({ x: pos.properties.x, y: pos.properties.y, z: pos.properties.z }) },
  'eat-when-hungry': { policy: eat, params: object({ below: int(1, 20) }) },
  'get-food': { policy: food, params: object({ how: { enum: ['harvest', 'cook', 'sow'] }, crop: defs.resource_id, seed: defs.resource_id, count: int(1, 64) }) },
  'fight-hostile': { policy: fight, params: object({ target: defs.resource_id }) },
  'flee-and-return': { policy: flee, params: object({}) },
  'guard-friend': { policy: guard, params: object({ player: defs.player_id, r: int(2, 8), stop: { type: 'boolean' } }) },
  seal_lava: { policy: seal, params: object({ liquid: { enum: ['lava', 'water'] }, radius: int(1, 8), block: defs.resource_id }) },
});
export function checkTask(task) {
  if (!task || typeof task.id !== 'string' || !/^[a-zA-Z0-9_-]{1,80}$/.test(task.id)) throw new Error('task requires a unique 1..80 character ID');
  if (!Object.hasOwn(skills, task.skill)) throw new Error('unknown skill');
  validate(task.params ?? {}, skills[task.skill].params, { root: contract('defs.json') });
  const p = task.params ?? {};
  if (task.skill !== 'mine-down-safely' && ['x', 'y', 'z'].some(k => p[k] !== undefined) && !(p.x !== undefined && p.z !== undefined && (task.skill === 'go-to' || p.y !== undefined))) throw new Error('incomplete coordinates');
  if (p.player && p.x !== undefined) throw new Error('choose player or coordinates');
  if (p.count !== undefined && p.total !== undefined) throw new Error('choose count or total');
  return { id: task.id, skill: task.skill, params: p };
}
export function loadPhraseIndex() {
  return Object.keys(skills).flatMap(skill => {
    const source = readFileSync(new URL(`./${skill}.js`, import.meta.url), 'utf8');
    const header = /^\/\/ phrases: (.+)$/m.exec(source)?.[1] || '';
    return header.split('|').map(s => ({ skill, phrase: s.trim() })).filter(x => x.phrase);
  }).sort((a, b) => b.phrase.length - a.phrase.length || a.skill.localeCompare(b.skill));
}
