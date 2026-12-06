import { contract, validate, validateContract } from './schema.mjs';
import { intentCells } from './intent.mjs';
import { OPTIONAL_OPERATIONS, optionalArgs, optionalPayload } from './survival-contract.mjs';
const NAME = /^[a-z][a-z0-9_]{0,63}$/;
export const OPERATIONS = Object.freeze(['mc.goto', 'mc.follow', 'mc.dig', 'mc.place', 'mc.collect', 'mc.blueprint', 'mc.fill_area', 'mc.clear_area', 'mc.take', 'mc.store', 'mc.pickup', 'mc.stop']);
export const ALL_OPERATIONS = Object.freeze([...OPERATIONS, ...OPTIONAL_OPERATIONS]);
export function checkConfig(config) {
  if (!config || typeof config.app !== 'string' || !config.app) throw new Error('an explicit app ID is required');
  validate(config.body, contract('defs.json').$defs.body_id);
  validate(config.owner, contract('defs.json').$defs.player_id);
  if (!NAME.test(config.state) || (config.query !== undefined && !NAME.test(config.query)) || (config.survival !== undefined && !NAME.test(config.survival))) throw new Error('use explicit AIDE-safe sensor names; dotted CraftMax methods are not AIDE names');
  const names = new Set();
  for (const [op, name] of Object.entries(config.operations || {})) {
    if (!ALL_OPERATIONS.includes(op) || !NAME.test(name) || names.has(name)) throw new Error('invalid or ambiguous operation mapping');
    names.add(name);
  }
  return config;
}
export function registration(registry, config) {
  const matches = registry?.apps?.filter(a => a.app?.id === config.app) || [];
  if (matches.length !== 1 || matches[0].connected !== true) throw new Error('no connected, unambiguous configured app');
  const app = matches[0];
  if (app.unchecked?.length) throw new Error('refusing unchecked registration schemas');
  return app;
}
export function capability(app, kind, name, payload) {
  const list = kind === 'act' ? app.actuators : app.sensors;
  const matches = (list || []).filter(x => x.name === name);
  if (!NAME.test(name) || matches.length !== 1) throw new Error(`unsupported capability: ${name}`);
  const cap = matches[0];
  if (kind === 'subscribe') {
    if (cap.subscribe?.reports !== 'state') throw new Error('state sensor must advertise state subscription');
  } else {
    const args = kind === 'pull' ? cap.pull?.args : cap.args;
    if (kind === 'pull' && !cap.pull) throw new Error(`sensor is not pullable: ${name}`);
    if (!args) throw new Error(`missing argument schema: ${name}`);
    validate(payload, args);
  }
  return cap;
}
export function translate(act, config) {
  if (!act || !ALL_OPERATIONS.includes(`mc.${act.kind}`)) throw new Error(`unsupported act: ${act?.kind}`);
  const op = `mc.${act.kind}`, file = `ops/${op}.json`;
  const allowed = new Set(Object.keys(optionalArgs[op]?.properties ?? contract(file).properties.args.properties));
  const args = {};
  for (const [key, value] of Object.entries(act)) {
    if (['kind', 'tag', 'timeout'].includes(key)) continue;
    if (!allowed.has(key)) throw new Error(`unsupported ${op} argument: ${key}`);
    args[key] = value;
  }
  const payload = { body: config.body, deadline_s: act.timeout ?? 60, args };
  if (optionalArgs[op]) validate(payload, optionalPayload(op));
  else validateContract(payload, file);
  intentCells(op, args); // Runtime composite bounds are stricter than structural JSON Schema.
  return { op, name: config.operations?.[op], payload };
}
export function normalize(state, queries, { body, owner, task, last = null, sequence = 1 }) {
  validateContract(state, 'events/mc.state.json');
  if (state.body !== body) throw new Error('state belongs to another body');
  const d = state.data, q = queries || {};
  const inventory = q.inventory?.inventory ?? d.inventory;
  const items = Object.create(null);
  for (const entry of inventory) items[entry.item] = (items[entry.item] || 0) + entry.count;
  const relative = pos => ({ dx: pos.x - d.pos.x, dy: pos.y - d.pos.y, dz: pos.z - d.pos.z, dist: Math.hypot(pos.x - d.pos.x, pos.y - d.pos.y, pos.z - d.pos.z) });
  const blocks = list => list.map(b => ({ name: b.block, pos: { ...b.pos }, ...relative(b.pos) }));
  return {
    connected: true, sequence, own: { pos: { ...d.pos }, hp: d.hp }, items,
    near: blocks(q.nearest_blocks?.blocks ?? d.near), view: blocks(d.scan),
    entities: (q.entities?.entities ?? d.entities).map(e => ({ ...e, ...relative(e.pos), name: e.player, isPlayer: !!e.player, isOwner: !!owner && e.player === owner })),
    owner: { ...d.owner, away_work: d.owner.away_work ?? 'off' },
    // CraftMax supplies observation time, not Minecraft daylight, yaw, food or collision data.
    time: null, observedAt: state.at, truncated: d.truncated ?? false, bodyTask: d.task,
    task, act: last,
  };
}
