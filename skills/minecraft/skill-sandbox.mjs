// Parse, never import/eval generated modules. This deliberately small pure-JS
// interpreter has no host functions, globals, prototypes, calls or loops.
// Acorn 8.15.0 (MIT) is vendored so offline verification needs no npm install.
import { parse } from './vendor/acorn.mjs';
import { createHash } from 'node:crypto';
import { translate } from './adapter.mjs';

const banned = new Set(['eval', 'Function', 'process', 'globalThis', 'global', 'window', 'self', 'fetch', 'XMLHttpRequest', 'WebSocket', 'require', 'import', 'constructor', 'prototype', '__proto__']);
const nodes = new Set(['BlockStatement', 'ReturnStatement', 'IfStatement', 'VariableDeclaration', 'VariableDeclarator', 'ExpressionStatement', 'AssignmentExpression', 'Identifier', 'Literal', 'ObjectExpression', 'Property', 'ArrayExpression', 'MemberExpression', 'ChainExpression', 'BinaryExpression', 'LogicalExpression', 'UnaryExpression', 'ConditionalExpression', 'EmptyStatement']);
const binary = {
  '+': (a,b) => a+b, '-': (a,b) => a-b, '*': (a,b) => a*b, '/': (a,b) => a/b, '%': (a,b) => a%b,
  '===': (a,b) => a===b, '!==': (a,b) => a!==b, '<': (a,b) => a<b, '>': (a,b) => a>b, '<=': (a,b) => a<=b, '>=': (a,b) => a>=b,
};
function key(node) {
  const name = node.type === 'Identifier' ? node.name : node.value;
  if (!['string', 'number'].includes(typeof name) || banned.has(String(name))) throw new Error('forbidden property');
  return name;
}
function literal(node) {
  if (node?.type === 'Literal' && !node.regex && typeof node.value !== 'bigint') return node.value;
  if (node?.type === 'ArrayExpression') return node.elements.map(literal);
  throw new Error('metadata must be literal');
}
function inspect(node, required, advertised) {
  if (!nodes.has(node.type)) throw new Error(`forbidden syntax: ${node.type}`);
  if (node.type === 'Identifier' && banned.has(node.name)) throw new Error(`forbidden identifier: ${node.name}`);
  if (node.type === 'Literal' && (node.regex || typeof node.value === 'bigint')) throw new Error('unsupported literal');
  if (node.type === 'ReturnStatement' && node.argument?.type !== 'ObjectExpression') throw new Error('return a literal output object');
  if (node.type === 'Property') {
    if (node.computed || node.method || node.kind !== 'init' || node.shorthand) throw new Error('only plain literal properties supported');
    const name = key(node.key);
    if (name === 'act') {
      if (node.value.type !== 'ObjectExpression' || node.value.properties.filter(p => !p.computed && key(p.key) === 'kind').length !== 1) throw new Error('act requires a literal object with one literal kind');
    }
    if (name === 'kind') {
      const op = `mc.${literal(node.value)}`;
      if (!required.includes(op) || !advertised.includes(op)) throw new Error(`unadvertised or undeclared operation: ${op}`);
    }
  }
  if (node.type === 'ObjectExpression') {
    const names = node.properties.map(p => { if (p.type !== 'Property') throw new Error('spread forbidden'); return key(p.key); });
    if (new Set(names).size !== names.length) throw new Error('duplicate property');
  }
  if (node.type === 'MemberExpression') {
    if (node.computed && node.property.type !== 'Literal') throw new Error('dynamic property access forbidden');
    key(node.property);
  }
  if (node.type === 'BinaryExpression' && !Object.hasOwn(binary, node.operator)) throw new Error('unsupported binary operator');
  if (node.type === 'LogicalExpression' && !['&&','||','??'].includes(node.operator)) throw new Error('unsupported logical operator');
  if (node.type === 'UnaryExpression' && !['!', '+', '-', 'typeof'].includes(node.operator)) throw new Error('unsupported unary operator');
  if (node.type === 'VariableDeclarator' && node.id.type !== 'Identifier') throw new Error('destructuring forbidden');
  if (node.type === 'VariableDeclaration' && !['const', 'let'].includes(node.kind)) throw new Error('only const/let declarations supported');
  if (node.type === 'AssignmentExpression' && (node.operator !== '=' || !['Identifier','MemberExpression'].includes(node.left.type))) throw new Error('only simple assignments supported');
}
// Explicit walk: braces matter here (an array's if must not capture the else).
function walk(node, fn) {
  fn(node);
  for (const value of Object.values(node)) {
    if (Array.isArray(value)) { for (const child of value) if (child?.type) walk(child, fn); }
    else if (value?.type) walk(value, fn);
  }
}
export function validateSkillSource(source, advertisedOps) {
  if (typeof source !== 'string' || Buffer.byteLength(source) > 32768) throw new Error('source exceeds 32 KiB');
  const ast = parse(source, { ecmaVersion: 2022, sourceType: 'module' });
  let fields = new Map();
  for (const statement of ast.body) {
    if (statement.type === 'ExportDefaultDeclaration' && statement.declaration.type === 'ObjectExpression' && ast.body.length === 1) {
      for (const p of statement.declaration.properties) {
        if (p.type !== 'Property' || p.computed || p.kind !== 'init') throw new Error('invalid skill export');
        const name = key(p.key);
        if (fields.has(name)) throw new Error('duplicate export');
        fields.set(name, p.value);
      }
    } else if (statement.type === 'ExportNamedDeclaration' && statement.declaration?.type === 'VariableDeclaration') {
      for (const d of statement.declaration.declarations) {
        if (d.id.type !== 'Identifier' || fields.has(d.id.name)) throw new Error('invalid export');
        fields.set(d.id.name, d.init);
      }
    } else if (statement.type === 'ExportNamedDeclaration' && statement.declaration?.type === 'FunctionDeclaration' && statement.declaration.id.name === 'step' && !fields.has('step')) fields.set('step', statement.declaration);
    else throw new Error('only literal skill exports allowed (imports and top-level effects forbidden)');
  }
  if ([...fields.keys()].some(k => !['id','description','requiredOps','phrases','step'].includes(k))) throw new Error('unknown skill export');
  const id = literal(fields.get('id')), description = literal(fields.get('description')), requiredOps = literal(fields.get('requiredOps'));
  const phrases = fields.has('phrases') ? literal(fields.get('phrases')) : [id.replaceAll('-', ' ')];
  if (typeof id !== 'string' || !/^[a-z][a-z0-9_-]{0,63}$/.test(id) || banned.has(id)) throw new Error('invalid skill ID');
  if (typeof description !== 'string' || !description.trim() || description.length > 1000) throw new Error('invalid description');
  if (!Array.isArray(requiredOps) || requiredOps.length > 32 || requiredOps.some(op => typeof op !== 'string' || !/^mc\.[a-z][a-z0-9_]*$/.test(op) || !advertisedOps.includes(op))) throw new Error('unadvertised requiredOps');
  if (!Array.isArray(phrases) || !phrases.length || phrases.length > 8 || phrases.some(p => typeof p !== 'string' || !/^[a-z][a-z0-9 -]{0,119}$/.test(p))) throw new Error('invalid phrases');
  const step = fields.get('step');
  if (!step || !['FunctionExpression','FunctionDeclaration','ArrowFunctionExpression'].includes(step.type) || step.async || step.generator || step.params.length !== 2 || step.params.some((p,i) => p.type !== 'Identifier' || p.name !== ['obs','mem'][i]) || step.body.type !== 'BlockStatement') throw new Error('step must be synchronous step(obs, mem) with a block body');
  // Validate every node, including unreachable branches, before any simulation.
  let count = 0;
  walk(step.body, node => {
    if (++count > 4000) throw new Error('AST budget exceeded');
    inspect(node, requiredOps, advertisedOps);
  });
  return Object.freeze({ id, description, requiredOps: Object.freeze([...new Set(requiredOps)]), phrases: Object.freeze([...phrases]), step: step.body });
}

function jsonCopy(value, maxLength = 65536) {
  const text = JSON.stringify(value, (_, v) => {
    if (typeof v === 'number' && !Number.isFinite(v)) throw new Error('non-finite sandbox number');
    return v;
  });
  if (text === undefined || text.length > maxLength) throw new Error('sandbox JSON budget exceeded');
  return JSON.parse(text);
}
function evaluate(body, obs, mem) {
  const scopes = [Object.assign(Object.create(null), { obs, mem, undefined })];
  const binding = name => scopes.findLast(scope => Object.hasOwn(scope, name));
  // A private sentinel propagates only through the uninterrupted optional chain.
  const shortCircuit = Symbol('optional chain');
  let fuel = 10000;
  const bounded = value => {
    if (value !== undefined) jsonCopy(value);
    return value;
  };
  const run = n => {
    if (!n || --fuel < 0) throw new Error('sandbox instruction budget exceeded');
    switch (n.type) {
      case 'BlockStatement': {
        scopes.push(Object.create(null));
        try { for (const s of n.body) { const r = run(s); if (r?.returned) return r; } }
        finally { scopes.pop(); }
        return;
      }
      case 'EmptyStatement': return;
      case 'ReturnStatement': return { returned: true, value: n.argument ? run(n.argument) : undefined };
      case 'IfStatement': return run(n.test) ? run(n.consequent) : n.alternate ? run(n.alternate) : undefined;
      case 'VariableDeclaration': for (const d of n.declarations) { if (binding(d.id.name)) throw new Error('duplicate/shadowed binding'); Object.defineProperty(scopes.at(-1), d.id.name, { value:bounded(d.init ? run(d.init) : undefined), enumerable:true, writable:n.kind === 'let' }); } return;
      case 'ExpressionStatement': run(n.expression); return;
      case 'Literal': return n.value;
      case 'Identifier': { const scope = binding(n.name); if (!scope) throw new Error(`unknown sandbox binding: ${n.name}`); return scope[n.name]; }
      case 'ObjectExpression': { const out = Object.create(null); for (const p of n.properties) out[key(p.key)] = run(p.value); return bounded(out); }
      case 'ArrayExpression': return bounded(n.elements.map(e => e ? run(e) : null));
      case 'ChainExpression': { const value = run(n.expression); return value === shortCircuit ? undefined : value; }
      case 'MemberExpression': { const obj = run(n.object), k = key(n.property); if (obj === shortCircuit || obj == null && n.optional) return shortCircuit; if (obj == null) throw new Error('null property access'); return Object.hasOwn(Object(obj), k) ? obj[k] : undefined; }
      case 'AssignmentExpression': {
        const value = bounded(run(n.right));
        if (n.left.type === 'Identifier') { const scope = binding(n.left.name); if (!scope || ['obs','mem','undefined'].includes(n.left.name)) throw new Error('invalid assignment'); scope[n.left.name] = value; }
        else { const target = run(n.left.object); if (!target || typeof target !== 'object') throw new Error('invalid assignment target'); const k = key(n.left.property); if (Array.isArray(target) && (k === 'length' || !/^(0|[1-9][0-9]{0,2})$/.test(String(k)))) throw new Error('array assignment index must be 0..999'); target[k] = value; bounded(target); }
        // Check the changed graph immediately (cycles and alias amplification).
        // Host observations can legitimately exceed the generated-state budget.
        // Reads do not allocate skill state; bindings, mutation targets, memory
        // and outputs still obey the 64 KiB bound (including cycles/aliases).
        for (const scope of scopes) for (const [name, v] of Object.entries(scope)) if (name !== 'obs') bounded(v);
        return value;
      }
      case 'BinaryExpression': { const a = run(n.left), b = run(n.right); if (!['===','!=='].includes(n.operator) && ((a !== null && typeof a === 'object') || (b !== null && typeof b === 'object'))) throw new Error('primitive operands required'); return bounded(binary[n.operator](a,b)); }
      case 'LogicalExpression': { const a = run(n.left); return n.operator === '&&' ? a && run(n.right) : n.operator === '||' ? a || run(n.right) : a ?? run(n.right); }
      case 'UnaryExpression': { const a = run(n.argument); if (n.operator === '!') return !a; if (n.operator === 'typeof') return typeof a; if (a !== null && typeof a === 'object') throw new Error('primitive operand required'); return n.operator === '+' ? +a : -a; }
      case 'ConditionalExpression': return run(n.test) ? run(n.consequent) : run(n.alternate);
      default: throw new Error(`unsupported sandbox syntax: ${n.type}`);
    }
  };
  return run(body)?.value;
}
export function sandboxSkill(source, advertisedOps) {
  const parsed = validateSkillSource(source, advertisedOps);
  return Object.freeze({ id: parsed.id, description: parsed.description, requiredOps: parsed.requiredOps, phrases: parsed.phrases,
    params: Object.freeze({ type: 'object', additionalProperties: false, properties: {} }), synthesized: true,
    digest: createHash('sha256').update(source).digest('hex'),
    policy(obs, mem) {
      const local = jsonCopy(mem), output = jsonCopy(evaluate(parsed.step, jsonCopy(obs, Infinity), local));
      if (!output || typeof output !== 'object' || Array.isArray(output)) throw new Error('step must return an output object');
      if (Object.keys(output).some(k => !['act','done','failed'].includes(k))) throw new Error('unknown output field');
      if (output.done !== undefined && typeof output.done !== 'boolean' || output.failed !== undefined && typeof output.failed !== 'string') throw new Error('invalid outcome');
      if (output.act) {
        const op = `mc.${output.act.kind}`;
        if (!parsed.requiredOps.includes(op) || !advertisedOps.includes(op)) throw new Error('unadvertised runtime operation');
        translate(output.act, { body: 'h_sandbox', operations: {} });
      }
      if (Number(!!output.act) + Number(output.done === true) + Number(!!output.failed) > 1) throw new Error('ambiguous outcome');
      const next = jsonCopy(local);
      for (const k of Object.keys(mem)) delete mem[k];
      Object.assign(mem, next);
      return output;
    },
  });
}
