// The worker owns CPU/memory lifetime; vm owns a JSON-only capability realm.
import vm from 'node:vm';
import { randomBytes } from 'node:crypto';
import { parentPort, workerData } from 'node:worker_threads';

const { code, params, initialState, tickMs, maxBytes } = workerData;
const realm = vm.createContext(Object.create(null), {
  codeGeneration: { strings: false, wasm: false }, microtaskMode: 'afterEvaluate',
});
const evaluate = source => new vm.Script(source).runInContext(realm, { timeout: tickMs });
const literal = value => JSON.stringify(value);
const controlName = `control_${randomBytes(24).toString('hex')}`;
const bootstrap = `
'use strict';
const ${controlName} = (() => {
  const parse = JSON.parse, stringify = JSON.stringify;
  const freeze = value => {
    if (value && typeof value === 'object' && !Object.isFrozen(value)) {
      for (const v of Object.values(value)) freeze(v);
      Object.freeze(value);
    }
    return value;
  };
  const callbacks = new Set(), pending = new Map();
  let queue = [], next = 0, aborted = false, done = false, failure = null, result;
  let snapshot = freeze(parse(${literal(JSON.stringify(initialState))}));
  class CancelledError extends Error { constructor() { super('Skill cancelled'); Object.defineProperty(this, 'name', {value:'CancelledError'}); } }
  const check = () => { if (aborted) throw new CancelledError(); };
  const send = (kind, payload) => {
    check();
    if (pending.size >= 64) throw new Error('Too many pending capabilities');
    return new Promise((resolve, reject) => {
      const id = ++next;
      queue.push({id, kind, payload: stringify(payload)});
      pending.set(id, {resolve, reject});
    });
  };
  // Preserve the getter rather than copying its value.
  const signalView = Object.create(null);
  Object.defineProperties(signalView, {
    aborted: {get: () => aborted}, throwIfAborted: {value: check},
  });
  Object.freeze(signalView);
  const ctx = Object.create(null);
  Object.defineProperties(ctx, {
    act: {value: (op, args = {}) => send('act', {op, args})},
    state: {value: () => { check(); return snapshot; }},
    sleep: {value: ms => send('sleep', {ms})},
    signal: {value: signalView},
    cancelled: {get: () => aborted},
    onCancel: {value: fn => {
      if (typeof fn !== 'function') throw new TypeError('Expected callback');
      if (callbacks.size >= 32) throw new Error('Too many cancel callbacks');
      if (aborted) fn(); else callbacks.add(fn);
      return () => callbacks.delete(fn);
    }},
    log: {value: msg => { check(); queue.push({kind:'log', payload:stringify(String(msg).slice(0,1024))});
      if (queue.length > 128) throw new Error('Telemetry limit exceeded'); }},
  });
  Object.freeze(ctx);
  const control = Object.freeze({
    drain: () => stringify(queue.splice(0)),
    deliver: text => {
      const m = parse(text);
      snapshot = freeze(m.state);
      const p = pending.get(m.id); if (!p) return;
      pending.delete(m.id);
      if (m.error) { const e = new Error(m.error); Object.defineProperty(e, 'name', {value:m.name || 'Error'}); p.reject(e); }
      else p.resolve(freeze(m.value));
    },
    cancel: () => {
      aborted = true;
      for (const p of pending.values()) p.reject(new CancelledError());
      pending.clear();
      for (const fn of callbacks) { try { fn(); } catch {} }
      callbacks.clear();
    },
    status: () => stringify({done, error: failure, value: result}),
    start: fn => {
      if (typeof fn !== 'function' || fn.constructor.name !== 'AsyncFunction' || fn.length !== 2)
        throw new Error('Expected async function run(ctx, params)');
      Promise.resolve(fn(ctx, freeze(parse(${literal(JSON.stringify(params))})))).then(
        value => { result = value; done = true; },
        e => { failure = {name: String(e?.name), message: String(e?.message)}; done = true; });
    },
  });
  // Freeze intrinsic graphs before loading any synthesized code. No host objects
  // or functions are injected. Constructor-based code generation is disabled.
  const seen = new Set();
  const harden = value => {
    if (!value || !['object','function'].includes(typeof value) || seen.has(value)) return;
    seen.add(value);
    for (const key of Reflect.ownKeys(value)) {
      const d = Object.getOwnPropertyDescriptor(value, key);
      if (d && 'value' in d) harden(d.value);
    }
    Object.freeze(value);
  };
  for (const value of [Object, Function, Array, Promise, Error, TypeError, RangeError,
    SyntaxError, ReferenceError, Number, String, Boolean, RegExp, Date, Map, Set,
    WeakMap, WeakSet, JSON, Math, Reflect, Symbol, BigInt,
    Object.getPrototypeOf(async function(){}), Object.getPrototypeOf(function*(){})]) harden(value);
  for (const name of ['process','require','module','fetch','fs','WebAssembly','SharedArrayBuffer',
    'Atomics','console','setTimeout','setInterval'])
    Object.defineProperty(globalThis, name, {value: undefined, writable:false, configurable:false});
  // Freeze the global bindings too: freezing Object itself does not prevent
  // guest reassignment of globalThis.Object, which our closures also resolve.
  for (const key of Reflect.ownKeys(globalThis)) {
    const d = Object.getOwnPropertyDescriptor(globalThis, key);
    if ('value' in d) {
      if (d.value !== globalThis) harden(d.value);
      Object.defineProperty(globalThis, key, {...d, writable:false, configurable:false});
    } else Object.defineProperty(globalThis, key, {...d, configurable:false});
  }
  return control;
})();`;

let stopped = false;
function stop(error) {
  if (stopped) return;
  stopped = true;
  parentPort.postMessage({kind:'error', error: {name:error.name, message:error.message}});
  parentPort.close();
}
try {
  evaluate(bootstrap);
  // Parse as a single expression: extra statements cannot run before validation.
  evaluate(`${controlName}.start((${code}\n))`);
  parentPort.on('message', message => {
    try {
      if (message.kind === 'cancel') evaluate(`${controlName}.cancel()` );
      else if (message.kind === 'reply') evaluate(`${controlName}.deliver(${literal(JSON.stringify(message))})`);
    } catch (e) { stop(e); }
  });
  function tick() {
    if (stopped) return;
    try {
      const messages = evaluate(`${controlName}.drain()` );
      if (messages.length > maxBytes) throw new Error('Capability message limit exceeded');
      for (const message of JSON.parse(messages)) parentPort.postMessage(message);
      const status = evaluate(`${controlName}.status()` );
      if (status.length > maxBytes) throw new Error('Result limit exceeded');
      const parsed = JSON.parse(status);
      if (parsed.done) {
        stopped = true;
        parentPort.postMessage({kind:'done', ...parsed});
        parentPort.close();
      } else setTimeout(tick, 2);
    } catch (e) { stop(e); }
  }
  parentPort.postMessage({kind: 'ready'});
  tick();
} catch (e) { stop(e); }
