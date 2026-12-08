// Zero-dependency validator for the pinned CraftMax schemas and registered arguments.
// Deliberately reject unsupported schema keywords rather than sending unchecked acts.
import { readFileSync } from 'node:fs';
import { validateIntent } from './intent.mjs';
const ROOT = new URL('./contracts/craftmax/', import.meta.url);
const cache = new Map();
export function contract(file) {
  if (!/^[a-z0-9_./-]+$/.test(file) || file.split('/').includes('..') || file.startsWith('/')) throw new Error('invalid contract path');
  if (!cache.has(file)) cache.set(file, JSON.parse(readFileSync(new URL(file, ROOT), 'utf8')));
  return cache.get(file);
}
const annotations = new Set(['$schema', '$id', '$defs', '$comment', 'title', 'description', 'default', 'examples', 'deprecated', 'readOnly', 'writeOnly']);
const keywords = new Set(['$ref', 'type', 'const', 'enum', 'properties', 'required', 'additionalProperties', 'items', 'uniqueItems', 'minimum', 'maximum', 'minLength', 'maxLength', 'pattern', 'minItems', 'maxItems', 'minProperties', 'maxProperties', 'oneOf', 'anyOf', 'allOf', 'not']);
function equal(a, b) {
  if (a === b || (Number.isNaN(a) && Number.isNaN(b))) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object' || Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a)) return a.length === b.length && a.every((x, i) => equal(x, b[i]));
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every(k => Object.hasOwn(b, k) && equal(a[k], b[k]));
}
export function validate(value, schema, { file = '', root = schema } = {}) {
  function reference(ref, doc, name) {
    const [refFile, pointer = ''] = ref.split('#');
    if (refFile && (!name || /^(?:https?:|\/)/.test(refFile))) throw new Error('external schema reference refused');
    const targetFile = refFile ? new URL(refFile, new URL(name, ROOT)).pathname.slice(ROOT.pathname.length) : name;
    const targetDoc = refFile ? contract(targetFile) : doc;
    let target = targetDoc;
    for (const part of pointer.split('/').slice(1)) target = target?.[part.replace(/~1/g, '/').replace(/~0/g, '~')];
    return { target, targetDoc, targetFile };
  }
  function supported(s, doc = root, name = file, parents = new Set()) {
    if (typeof s === 'boolean') return;
    if (!s || typeof s !== 'object' || Array.isArray(s)) throw new Error('invalid schema');
    if (parents.has(s)) throw new Error('recursive schemas are not supported');
    const next = new Set(parents).add(s);
    for (const k of Object.keys(s)) if (!annotations.has(k) && !keywords.has(k)) throw new Error(`unsupported schema keyword ${k}`);
    if (s.$ref) {
      const { target, targetDoc, targetFile } = reference(s.$ref, doc, name);
      supported(target, targetDoc, targetFile, next);
    }
    for (const field of ['properties', '$defs']) for (const child of Object.values(s[field] || {})) supported(child, doc, name, next);
    for (const field of ['items', 'not', 'additionalProperties']) if (s[field] !== undefined) supported(s[field], doc, name, next);
    for (const field of ['oneOf', 'anyOf', 'allOf']) for (const child of s[field] || []) supported(child, doc, name, next);
  }
  // Inspect every branch before validation. An unsupported keyword under `not`
  // or a losing oneOf branch must not be swallowed as an ordinary non-match.
  supported(schema);
  function check(v, s, doc, name, path) {
    if (s === true) return;
    if (s === false || !s || typeof s !== 'object' || Array.isArray(s)) throw new Error(`${path}: invalid schema`);
    for (const k of Object.keys(s)) if (!annotations.has(k) && !keywords.has(k)) throw new Error(`${path}: unsupported schema keyword ${k}`);
    if (s.$ref) {
      const { target, targetDoc, targetFile } = reference(s.$ref, doc, name);
      check(v, target, targetDoc, targetFile, path);
    }
    const matches = (sub) => { try { check(v, sub, doc, name, path); return true; } catch { return false; } };
    if (s.oneOf && s.oneOf.filter(matches).length !== 1) throw new Error(`${path}: oneOf mismatch`);
    if (s.anyOf && !s.anyOf.some(matches)) throw new Error(`${path}: anyOf mismatch`);
    if (s.allOf) for (const sub of s.allOf) check(v, sub, doc, name, path);
    if (s.not && matches(s.not)) throw new Error(`${path}: forbidden value`);
    const types = { object: v !== null && typeof v === 'object' && !Array.isArray(v), array: Array.isArray(v), integer: Number.isSafeInteger(v), number: typeof v === 'number' && Number.isFinite(v), string: typeof v === 'string', boolean: typeof v === 'boolean', null: v === null };
    if (s.type && !(Array.isArray(s.type) ? s.type : [s.type]).some(t => types[t])) throw new Error(`${path}: expected ${s.type}`);
    if ('const' in s && !equal(v, s.const)) throw new Error(`${path}: const mismatch`);
    if (s.enum && !s.enum.some(x => equal(v, x))) throw new Error(`${path}: enum mismatch`);
    if (typeof v === 'number' && ((s.minimum !== undefined && v < s.minimum) || (s.maximum !== undefined && v > s.maximum))) throw new Error(`${path}: number out of range`);
    if (typeof v === 'string') {
      if ((s.minLength !== undefined && [...v].length < s.minLength) || (s.maxLength !== undefined && [...v].length > s.maxLength) || (s.pattern && !new RegExp(s.pattern, 'u').test(v))) throw new Error(`${path}: invalid string`);
    }
    if (Array.isArray(v)) {
      if ((s.minItems !== undefined && v.length < s.minItems) || (s.maxItems !== undefined && v.length > s.maxItems)) throw new Error(`${path}: invalid array length`);
      if (s.uniqueItems && v.some((x, i) => v.slice(0, i).some(y => equal(x, y)))) throw new Error(`${path}: duplicate array item`);
      if (s.items !== undefined) v.forEach((x, i) => check(x, s.items, doc, name, `${path}[${i}]`));
    } else if (types.object) {
      if ((s.minProperties !== undefined && Object.keys(v).length < s.minProperties) || (s.maxProperties !== undefined && Object.keys(v).length > s.maxProperties)) throw new Error(`${path}: invalid property count`);
      for (const k of s.required || []) if (!Object.hasOwn(v, k)) throw new Error(`${path}: missing ${k}`);
      for (const [k, x] of Object.entries(v)) {
        if (Object.hasOwn(s.properties || {}, k)) check(x, s.properties[k], doc, name, `${path}.${k}`);
        else if (s.additionalProperties === false) throw new Error(`${path}: unexpected ${k}`);
        else if (typeof s.additionalProperties === 'object') check(x, s.additionalProperties, doc, name, `${path}.${k}`);
      }
    }
  }
  check(value, schema, root, file, '$');
  return value;
}
export function validateContract(value, file, pointer) {
  const root = contract(file);
  return validate(value, pointer ? root.$defs[pointer] : root, { file, root });
}
export function validateReceipt(value, op, intent) {
  validateContract(value, 'result.schema.json');
  if (value.status === 'done') validateContract(value, `ops/${op}.json`, 'done');
  if (intent) validateIntent(value, op, intent);
  return value;
}
