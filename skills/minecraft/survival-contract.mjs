// Offline adapter seam, NOT a frozen CraftMax protocol extension. See README.md.
// Argument concepts come from coworld-minecraft/bot/skills/oss-acts.js.
import { contract, validate } from './schema.mjs';
const d = contract('defs.json').$defs;
const integer = (minimum, maximum) => ({ type: 'integer', minimum, maximum });
const object = (properties, required = []) => ({ type: 'object', additionalProperties: false, properties, required });
const xyz = d.pos.properties;
// State has no aggression bit. Exclude conditionally hostile spiders as well as
// wolves/endermen/piglins rather than infer aggression from species or daylight.
export const hostilePattern = '^minecraft:(zombie|husk|drowned|skeleton|stray|wither_skeleton|creeper|witch|slime|magma_cube|silverfish|endermite|pillager|vindicator|evoker|phantom|blaze|ghast|hoglin|zoglin|piglin_brute|warden|wither)$';
export const smeltOutputs = Object.freeze(Object.fromEntries([
  ['raw_iron', 'iron_ingot'], ['beef', 'cooked_beef'], ['porkchop', 'cooked_porkchop'],
  ['chicken', 'cooked_chicken'], ['mutton', 'cooked_mutton'], ['rabbit', 'cooked_rabbit'],
  ['cod', 'cooked_cod'], ['salmon', 'cooked_salmon'], ['potato', 'baked_potato'],
].map(([a, b]) => [`minecraft:${a}`, `minecraft:${b}`])));
export const optionalArgs = Object.freeze({
  'mc.craft': object({ item: d.resource_id, count: integer(1, 64) }, ['item', 'count']),
  'mc.smelt': object({ item: { enum: Object.keys(smeltOutputs) }, count: integer(1, 64) }, ['item', 'count']),
  'mc.torch': object(xyz, ['x', 'y', 'z']),
  'mc.harvest': object({ crop: { enum: ['minecraft:wheat', 'minecraft:carrot', 'minecraft:potato', 'minecraft:beetroot'] }, count: integer(1, 64) }, ['crop', 'count']),
  'mc.till_sow': object({ ...xyz, seed: d.resource_id }, ['x', 'y', 'z', 'seed']),
  'mc.explore': object({ goal: { enum: ['search', 'descend', 'surface'] }, y: xyz.y, distance: integer(1, 32) }, ['goal', 'distance']),
  'mc.attack': object({ mob: { type: 'string', pattern: hostilePattern } }, ['mob']),
  'mc.eat': object({ item: d.resource_id }, ['item']),
  'mc.sleep': object(xyz, ['x', 'y', 'z']),
});
export const OPTIONAL_OPERATIONS = Object.freeze(Object.keys(optionalArgs));
export function optionalPayload(op) {
  return object({ body: d.body_id, deadline_s: d.deadline_s, args: optionalArgs[op] }, ['body', 'deadline_s', 'args']);
}
// These fields are optional observations, never inferred from wall time or body kind.
export const survivalStateSchema = object({ body: d.body_id, food: integer(0, 20), daylight: { type: 'boolean' }, light: integer(0, 15), sky: integer(0, 15) }, ['body']);
export function validateOptionalReceipt(r, op, payload) {
  validate(r, object({ status: { enum: ['done', 'failed', 'rejected', 'timed_out'] }, code: { type: 'string', minLength: 1, maxLength: 80 }, note: { type: 'string', maxLength: 2000 }, evidence: object({ item: d.resource_id, count: integer(0, 64), pos: d.pos, mob: d.resource_id }) }, ['status', 'code', 'note', 'evidence']));
  const e = r.evidence, a = payload.args;
  if (r.status === 'rejected' && Object.keys(e).length) throw new Error('rejected optional receipt cannot claim progress');
  if (r.status === 'done' && r.code !== op.slice(3)) throw new Error('optional receipt belongs to another operation');
  if (['mc.craft', 'mc.smelt', 'mc.harvest'].includes(op) && (r.status === 'done' || e.item !== undefined || e.count !== undefined)) {
    // Bind output to the exact recipe/crop, including partial non-success progress.
    // Fresh inventory still determines strategy progress, not this claimed count.
    const expected = op === 'mc.smelt' ? smeltOutputs[a.item] : op === 'mc.harvest' ? a.crop : a.item;
    if (e.item !== expected || !Number.isSafeInteger(e.count) || e.count < 1 || e.count > a.count || r.status === 'rejected') throw new Error('optional receipt contradicts item/count intent');
  }
  if (op === 'mc.attack' && (r.status === 'done' || e.mob !== undefined) && e.mob !== a.mob) throw new Error('optional receipt contradicts attack intent');
  if (['mc.eat', 'mc.till_sow'].includes(op) && (r.status === 'done' || e.item !== undefined || e.count !== undefined)) {
    if (e.item !== (a.item || a.seed) || e.count !== 1 || r.status === 'rejected') throw new Error('optional receipt contradicts consumed item intent');
  }
  if (['mc.sleep', 'mc.torch', 'mc.till_sow'].includes(op) && (r.status === 'done' || e.pos !== undefined)) {
    if (!e.pos || !['x', 'y', 'z'].every(k => e.pos[k] === a[k])) throw new Error('optional receipt contradicts position intent');
  }
  if (op === 'mc.explore' && r.status === 'done' && !e.pos) throw new Error('explore receipt missing terminal position');
  return r;
}
