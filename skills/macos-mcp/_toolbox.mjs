import { createHash } from 'node:crypto';
import { Work } from './_budget.mjs';
export { CatalogBudget, Work } from './_budget.mjs';

// Exhaustion is not a nonmatching branch: unwind the entire evaluation before
// returning false, so not even a later successful anyOf arm can hide it.
function bounded(work, fn) {
  try { return !work.exhausted && fn(); }
  catch (e) { if (e?.message === 'resource_exhausted') return false; throw e; }
}
import mcp from '../../spec/messages/mcp.schema.json' with { type: 'json' };
import macos from '../../spec/messages/macos.schema.json' with { type: 'json' };

export const TYPES = Object.freeze({
  'mcp.catalog': ['mcp-catalog-args', 'mcp-catalog-result', 'mcp.bridge'],
  'mcp.call': ['mcp-call', 'mcp-call-result', 'mcp.bridge'],
  'mcp.write_call': ['mcp-write-call', 'mcp-call-result', 'mcp.write'],
  'macos.script': ['macos-script', 'macos-script-result', 'macos.automation'],
  'macos.step': ['macos-step-args', 'macos-empty', 'macos.step'],
});
const keywords = new Set(['$ref', '$defs', '$schema', 'title', 'description', 'type', 'const', 'enum',
  'anyOf', 'oneOf', 'allOf', 'properties', 'required', 'additionalProperties', 'items',
  'minItems', 'maxItems', 'minimum', 'maximum', 'minLength', 'maxLength', 'pattern']);

// JSON equality ignores object insertion order and treats -0 as 0. Using text
// equality here can turn two equivalent oneOf arms into one apparent match.
export function jsonEqual(a, b, work = new Work()) {
  return bounded(work, () => equal(a, b, work, 0));
}
function equal(a, b, work, depth) {
  work.visit(depth);
  if (a === b) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object'
      || Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a)) return a.length === b.length && a.every((v, i) => equal(v, b[i], work, depth + 1));
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length
    && keys.every(k => Object.hasOwn(b, k) && equal(a[k], b[k], work, depth + 1));
}

// Deliberately bounded JSON Schema subset. Unsupported constraints refuse even
// in an optional/unused property: no silently ignored validation semantics.
export function matches(schema, value, root = schema, depth = 0, work = new Work()) {
  return bounded(work, () => match(schema, value, root, depth, work));
}
function match(schema, value, root, depth, work) {
  work.visit(depth);
  if (typeof schema === 'boolean') return schema;
  if (depth > 64 || !schema || typeof schema !== 'object' || Array.isArray(schema)
      || Object.keys(schema).some(k => !keywords.has(k))) return false;
  const check = (s, v) => match(s, v, root, depth + 1, work);
  if (schema.$ref) {
    work.visit(depth); // pointer dereference, separately from target visit
    if (!/^#\/\$defs\/[^/]+$/.test(schema.$ref)) return false;
    if (!check(root.$defs?.[schema.$ref.slice(8)], value)) return false;
  }
  if ('const' in schema && !equal(value, schema.const, work, depth + 1)) return false;
  if (schema.enum && !schema.enum.some(v => { work.visit(depth); return equal(v, value, work, depth + 1); })) return false;
  if (schema.anyOf && !schema.anyOf.some(s => { work.visit(depth); return check(s, value); })) return false;
  if (schema.oneOf && schema.oneOf.reduce((n, s) => { work.visit(depth); return n + Number(check(s, value)); }, 0) !== 1) return false;
  if (schema.allOf && !schema.allOf.every(s => { work.visit(depth); return check(s, value); })) return false;
  const types = { object: v => v !== null && typeof v === 'object' && !Array.isArray(v),
    array: Array.isArray, string: v => typeof v === 'string', boolean: v => typeof v === 'boolean',
    null: v => v === null, number: v => typeof v === 'number' && Number.isFinite(v),
    integer: v => Number.isSafeInteger(v) || (typeof v === 'bigint'
      && schema.maximum === 18446744073709551615 && v >= BigInt(schema.minimum ?? 0)
      && v <= 18446744073709551615n) };
  if (schema.type !== undefined && (typeof schema.type !== 'string'
      || !Object.hasOwn(types, schema.type) || !types[schema.type](value))) return false;
  // JSON Schema keywords apply to the instance's kind, even without `type`.
  // Composition and local refs frequently place constraints in separate arms.
  if (types.object(value)) {
    if ((schema.required || []).some(k => !Object.hasOwn(value, k))) return false;
    for (const [k, v] of Object.entries(value)) {
      if (Object.hasOwn(schema.properties || {}, k)) { if (!check(schema.properties[k], v)) return false; }
      else if (schema.additionalProperties === false) return false;
      else if (typeof schema.additionalProperties === 'object' && !check(schema.additionalProperties, v)) return false;
    }
  }
  if (Array.isArray(value)) {
    if (value.length < (schema.minItems ?? 0) || value.length > (schema.maxItems ?? Infinity)
        || (Object.hasOwn(schema, 'items') && !value.every(v => check(schema.items, v)))) return false;
  }
  if (typeof value === 'string') {
    if ([...value].length < (schema.minLength ?? 0) || [...value].length > (schema.maxLength ?? Infinity)
        || (schema.pattern && !new RegExp(schema.pattern, 'u').test(value))) return false;
  }
  if (typeof value === 'number' && (value < (schema.minimum ?? -Infinity) || value > (schema.maximum ?? Infinity))) return false;
  return true;
}
export function wire(type, value) {
  const root = type.startsWith('mcp-') ? mcp : macos;
  return matches(root.$defs[type], value, root);
}
export function supported(schema, depth = 0, work = new Work()) {
  return bounded(work, () => support(schema, schema, depth, work));
}
function support(schema, root, depth, work) {
  work.visit(depth);
  if (typeof schema === 'boolean') return true;
  if (!schema || typeof schema !== 'object' || Array.isArray(schema)
      || Object.keys(schema).some(k => !keywords.has(k))) return false;
  const check = s => support(s, root, depth + 1, work);
  if (Object.hasOwn(schema, '$ref')) {
    work.visit(depth);
    if (typeof schema.$ref !== 'string' || !/^#\/\$defs\/[^/]+$/.test(schema.$ref)
        || !Object.hasOwn(root.$defs || {}, schema.$ref.slice(8))
        || !check(root.$defs[schema.$ref.slice(8)])) return false;
  }
  for (const k of ['properties', '$defs']) {
    if (!Object.hasOwn(schema, k)) continue;
    if (!schema[k] || typeof schema[k] !== 'object' || Array.isArray(schema[k])) return false;
    for (const name in schema[k]) if (Object.hasOwn(schema[k], name) && !check(schema[k][name])) return false;
  }
  for (const k of ['anyOf', 'allOf', 'oneOf', 'enum']) {
    if (!Object.hasOwn(schema, k)) continue;
    if (!Array.isArray(schema[k])) return false;
    for (const branch of schema[k]) {
      work.visit(depth);
      if (k !== 'enum' && !check(branch)) return false;
    }
  }
  return (!Object.hasOwn(schema, 'items') || check(schema.items))
    && (typeof schema.additionalProperties !== 'object' || check(schema.additionalProperties));
}
export const digest = text => createHash('sha256').update(text, 'utf8').digest('hex');
const secretKey = /password|passwd|secret|token|authorization|api[_-]?key|credential|private[_-]?key|\botp\b|\bcvc\b|\bcvv\b/i;
export function publicOnly(value, depth = 0) {
  if (depth > 64) return false;
  if (typeof value === 'string') return !/\bBearer\s+\S+|-----BEGIN .*PRIVATE KEY-----/i.test(value);
  if (value === null || typeof value === 'boolean') return true;
  if (typeof value === 'number') return Number.isFinite(value);
  if (typeof value === 'bigint') return value >= 0n && value <= 18446744073709551615n;
  if (Array.isArray(value)) return value.every(v => publicOnly(v, depth + 1));
  if (!value || typeof value !== 'object') return false;
  return Object.entries(value).every(([k, v]) => !secretKey.test(k) && publicOnly(v, depth + 1));
}
export const act = (op, args, mem = {}) => ({ act: { op, args }, mem });
export const done = () => ({ outcome: 'completed', detail: 'host_receipt_verified' });
export function callArgs(request) {
  if (!request || !publicOnly(request.args)) throw new Error('public_args_required');
  return { server: request.server, tool: request.tool, account: request.account,
    args_json: JSON.stringify(request.args), ...(request.summary === undefined ? {} : { summary: request.summary }) };
}
export function scriptMatches(a, b) {
  return a.kind === b.kind && (a.kind === 'applescript'
    ? a.target_bundle_id === b.target_bundle_id && a.template_id === b.template_id
    : a.shortcut_name === b.shortcut_name);
}
export const excluded = id => typeof id !== 'string' || /^com\.softmax\.|^com\.apple\.systemevents$/i.test(id);
export function protectedUI(ui) {
  return !ui || ui.authDialog !== false || ui.secureTextField !== false || ui.systemAuth !== false
    || /password|keychain|system auth|AXSecureTextField|passkey|verification code/i.test(ui.label || '');
}
