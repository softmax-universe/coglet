import { createHash } from 'node:crypto';

// Private FactoryRuntime data format, not a wire/ABI or installation format.
// This interpreter has no act, provider, filesystem, eval or promotion port.
const MAX_BYTES = 65536;
const own = (o, k) => Object.hasOwn(o, k);
const fail = message => { throw new Error(`Capsule: ${message}`); };
function copy(value) {
  const text = JSON.stringify(value);
  if (!text || Buffer.byteLength(text) > MAX_BYTES) fail('JSON limit exceeded');
  return JSON.parse(text);
}
function canonical(value) {
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (value && typeof value === 'object') return `{${Object.keys(value).sort().map(k => `${JSON.stringify(k)}:${canonical(value[k])}`).join(',')}}`;
  return JSON.stringify(value);
}
const equal = (a, b) => canonical(a) === canonical(b);
export const capsuleDigest = value => `sha256:${createHash('sha256').update(canonical(copy(value))).digest('hex')}`;
const hash = value => typeof value === 'string' && /^sha256:[0-9a-f]{64}$/.test(value);
function object(value) { return value && typeof value === 'object' && !Array.isArray(value); }
function keys(value, required) {
  if (!object(value) || !equal(Object.keys(value).sort(), [...required].sort())) fail('invalid fields');
}
function name(value) {
  if (typeof value !== 'string' || !/^[a-zA-Z][a-zA-Z0-9_]{0,63}$/.test(value) ||
      ['constructor', 'prototype', '__proto__'].includes(value)) fail('invalid name');
}
function path(value) {
  if (!Array.isArray(value) || !value.length || value.length > 16) fail('invalid state path');
  value.forEach(name);
}
function read(state, parts) {
  let result = state;
  for (const part of parts) {
    if (!object(result) || !own(result, part)) fail('missing state path');
    result = result[part];
  }
  return result;
}
function write(state, parts, value) {
  const parent = parts.length === 1 ? state : read(state, parts.slice(0, -1));
  if (!object(parent)) fail('invalid write parent');
  Object.defineProperty(parent, parts.at(-1), {value:copy(value), enumerable:true, writable:true, configurable:true});
}
function checkType(value, type) {
  return type === 'integer' ? Number.isSafeInteger(value) :
    type === 'string' ? typeof value === 'string' : type === 'boolean' && typeof value === 'boolean';
}
function parameters(schema, params) {
  if (!object(schema) || !Object.keys(schema).length || Object.keys(schema).length > 32) fail('unparameterized capsule');
  if (!object(params) || !equal(Object.keys(schema).sort(), Object.keys(params).sort())) fail('parameter bindings mismatch');
  for (const [key, type] of Object.entries(schema)) {
    name(key);
    if (!checkType(params[key], type)) fail('parameter type mismatch');
  }
}
// Expressions are tagged data, never source strings. Literals may contain any JSON.
function expression(expr, schema, used, depth = 0) {
  if (depth > 16 || !object(expr) || Object.keys(expr).length !== 1) fail('invalid expression');
  if (own(expr, 'param')) {
    name(expr.param);
    if (!own(schema, expr.param)) fail('unknown parameter');
    used.add(expr.param);
  } else if (own(expr, 'state')) path(expr.state);
  else if (own(expr, 'literal')) copy(expr.literal);
  else if (own(expr, 'record')) {
    if (!object(expr.record)) fail('invalid record expression');
    for (const [key, value] of Object.entries(expr.record)) { name(key); expression(value, schema, used, depth + 1); }
  } else fail('unknown expression');
}
function evaluate(expr, params, state) {
  if (own(expr, 'param')) return copy(params[expr.param]);
  if (own(expr, 'state')) return copy(read(state, expr.state));
  if (own(expr, 'literal')) return copy(expr.literal);
  return copy(Object.fromEntries(Object.entries(expr.record).map(([k, v]) => [k, evaluate(v, params, state)])));
}
function guards(list, schema, used) {
  if (!Array.isArray(list) || !list.length || list.length > 32) fail('guards required');
  for (const guard of list) { keys(guard, ['path', 'equals']); path(guard.path); expression(guard.equals, schema, used); }
}
function validate(capsule) {
  keys(capsule, ['version', 'sourceSkill', 'traceDigest', 'parameters', 'regions', 'residual']);
  if (capsule.version !== 1 || !hash(capsule.sourceSkill) || !hash(capsule.traceDigest)) fail('invalid source identity');
  const schema = capsule.parameters;
  if (!object(schema) || !Object.keys(schema).length) fail('unparameterized capsule');
  const used = new Set();
  if (!Array.isArray(capsule.regions) || capsule.regions.length < 2 || capsule.regions.length > 64) fail('multi-step trace required');
  for (const region of capsule.regions) {
    keys(region, ['op', 'args', 'pre', 'post', 'writes']);
    if (typeof region.op !== 'string' || !/^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$/.test(region.op) ||
        /^(manage|factory|llm)\./.test(region.op)) fail('forbidden deterministic operation');
    expression(region.args, schema, used);
    guards(region.pre, schema, used); guards(region.post, schema, used);
    if (!Array.isArray(region.writes) || !region.writes.length || region.writes.length > 32) fail('invalid writes');
    for (const change of region.writes) {
      keys(change, ['path', 'value']); path(change.path); expression(change.value, schema, used);
    }
  }
  if (!equal([...used].sort(), Object.keys(schema).sort())) fail('unused parameter slots');
  keys(capsule.residual, ['op', 'instructions']);
  if (capsule.residual.op !== 'llm.complete' || typeof capsule.residual.instructions !== 'string' ||
      !capsule.residual.instructions.trim() || capsule.residual.instructions.length > 4000) fail('explicit residual required');
}
function grants(capsule, primitives) {
  if (!object(primitives)) fail('adapter grants required');
  for (const op of [...capsule.regions.map(r => r.op), 'llm.complete']) {
    if (!own(primitives, op) || !primitives[op]) fail(`ungranted operation ${op}`);
  }
}
function matches(list, params, state) {
  return list.every(g => {
    try { return equal(read(state, g.path), evaluate(g.equals, params, state)); }
    catch { return false; }
  });
}
function advance(region, params, state) {
  if (!matches(region.pre, params, state)) return {reason:'precondition'};
  const next = copy(state);
  try {
    // All RHS values refer to the region's entry snapshot (parallel assignment).
    for (const change of region.writes) write(next, change.path, evaluate(change.value, params, state));
    copy(next);
    if (!matches(region.post, params, next)) return {reason:'postcondition'};
    return {state:next, args:evaluate(region.args, params, state)};
  } catch { return {reason:'state binding'}; }
}
function replay(capsule, params, initialState) {
  let state = copy(initialState);
  if (!object(state)) fail('state object required');
  const actions = [];
  for (const [index, region] of capsule.regions.entries()) {
    const next = advance(region, params, state);
    if (next.reason) return {status:'residual', state, stateHash:capsuleDigest(state), actions,
      request:{op:'llm.complete', input:{instructions:capsule.residual.instructions,
        sourceSkill:capsule.sourceSkill, region:index, reason:next.reason, params:copy(params), state:copy(state)}}};
    state = next.state;
    actions.push({op:region.op, args:next.args});
  }
  return {status:'completed', state, stateHash:capsuleDigest(state), actions};
}

/** Compile an annotated archived invocation, never prose/JS. `recorded` contains
 * actual args and before/after snapshots; typed templates must reproduce them.
 * Caller owns archive authenticity. Output is ONLY an unsigned tested Candidate;
 * it has no apply path and must pass the embedding's existing signed admission.
 */
export function compileCapsule({ticket, trace, primitives}) {
  if (typeof ticket !== 'string' || !/^[0-9a-f]{32}$/.test(ticket)) fail('invalid ticket');
  trace = copy(trace);
  keys(trace, ['sourceSkill', 'parameters', 'bindings', 'steps', 'residual']);
  parameters(trace.parameters, trace.bindings);
  if (!Array.isArray(trace.steps)) fail('trace steps required');
  const capsule = {version:1, sourceSkill:trace.sourceSkill, traceDigest:capsuleDigest(trace),
    parameters:trace.parameters, regions:trace.steps.map(step => {
      keys(step, ['region', 'recorded']);
      return step.region;
    }), residual:trace.residual};
  validate(capsule); grants(capsule, primitives);
  let previous;
  for (const {region, recorded} of trace.steps) {
    keys(recorded, ['args', 'before', 'after']);
    if (previous && !equal(previous, recorded.before)) fail('discontinuous archived trace');
    const next = advance(region, trace.bindings, recorded.before);
    if (next.reason || !equal(next.args, recorded.args) || !equal(next.state, recorded.after)) fail('ungrounded region');
    previous = recorded.after;
  }
  const trial = replay(capsule, trace.bindings, trace.steps[0].recorded.before);
  if (trial.status !== 'completed') fail('archive trial failed');
  return copy({kind:'candidate', ticket, capsule, trial});
}

/** Offline replay only. `verifySignature` is the trusted embedding's existing
 * admission verifier, not a caller-supplied flag in the capsule. It verifies the
 * complete canonical payload string and signature. No signing keys live here.
 * A residual request is returned as data; only the caller may dispatch it after
 * its normal grant checks. `actions` likewise describes plans, not live effects.
 */
export async function replayCapsule(envelope, {verifySignature, params, initialState, primitives} = {}) {
  envelope = copy(envelope);
  keys(envelope, ['capsule', 'signature']);
  if (typeof envelope.signature !== 'string' || !envelope.signature || typeof verifySignature !== 'function') fail('signed capsule required');
  const {capsule, signature} = envelope;
  if (await verifySignature(canonical(capsule), signature) !== true) fail('signature rejected');
  validate(capsule);
  params = copy(params); parameters(capsule.parameters, params);
  grants(capsule, primitives);
  return replay(capsule, params, initialState);
}
