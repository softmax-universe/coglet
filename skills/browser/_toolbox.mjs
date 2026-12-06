import schema from '../../spec/messages/browser.schema.json' with { type: 'json' };

export const OUTCOMES = Object.freeze(['completed', 'stopped_by_user', 'refused',
  'credential_rejected', 'inference_unavailable', 'budget_exhausted', 'no_progress']);
const ARG_TYPES = Object.freeze({
  'browser.open': 'browser-open', 'browser.snapshot': 'browser-snapshot-args',
  'browser.extract': 'browser-extract-args', 'browser.batch': 'browser-batch',
  'browser.commit': 'browser-commit', 'browser.keep': 'browser-keep',
});
export const RESULT_TYPES = Object.freeze({
  'browser.open': 'browser-snapshot-result', 'browser.snapshot': 'browser-snapshot-result',
  'browser.extract': 'browser-extract-result', 'browser.batch': 'browser-batch-result',
  'browser.commit': 'browser-commit-result', 'browser.keep': 'browser-empty',
});

// This deliberately small validator implements only the constructs in the frozen
// browser schema. Unknown schema constructs fail closed, not silently open.
export function matchesSchema(type, value) {
  function check(s, v) {
    if (s.$ref) return check(schema.$defs[s.$ref.split('/').at(-1)], v);
    const supported = new Set(['$ref', 'type', 'const', 'anyOf', 'allOf', 'properties',
      'required', 'additionalProperties', 'items', 'minItems', 'maxItems',
      'minimum', 'maximum', 'minLength', 'maxLength', 'pattern']);
    if (Object.keys(s).some(k => !supported.has(k))) return false;
    if ('const' in s && v !== s.const) return false;
    if (s.anyOf && !s.anyOf.some(x => check(x, v))) return false;
    if (s.allOf && !s.allOf.every(x => check(x, v))) return false;
    if (s.type === 'object') {
      if (!v || typeof v !== 'object' || Array.isArray(v)) return false;
      if ((s.required || []).some(k => !Object.hasOwn(v, k))) return false;
      if (s.additionalProperties === false && Object.keys(v).some(k => !Object.hasOwn(s.properties, k))) return false;
      if (Object.entries(s.properties).some(([k, t]) => Object.hasOwn(v, k) && !check(t, v[k]))) return false;
    } else if (s.type === 'array') {
      if (!Array.isArray(v) || v.length < s.minItems || v.length > s.maxItems || !v.every(x => check(s.items, x))) return false;
    } else if (s.type === 'integer') {
      // A CBOR adapter supplies large u64s as bigint, never rounded JSON numbers.
      if (typeof v === 'bigint') {
        if (s.maximum <= Number.MAX_SAFE_INTEGER || v < BigInt(s.minimum)
            || v > 18446744073709551615n) return false;
      } else if (!Number.isSafeInteger(v) || v < s.minimum || v > s.maximum) return false;
    } else if (s.type === 'boolean' && typeof v !== 'boolean') return false;
    else if (s.type === 'string') {
      if (typeof v !== 'string') return false;
      const n = [...v].length;
      if (n < s.minLength || n > s.maxLength || (s.pattern && !new RegExp(s.pattern, 'u').test(v))) return false;
    }
    return true;
  }
  return Object.hasOwn(schema.$defs, type) && check(schema.$defs[type], value);
}

export function protectedControl(node) {
  // Wire snapshots intentionally omit DOM type/autocomplete. The extension's
  // [redacted] marker is authoritative; names are an extra conservative fence.
  return node?.name === '[redacted]' || /password|passkey|webauthn|one[- ]time[- ]code|verification[- ]code|security[- ]code|two[- ]factor|\b2fa\b|\botp\b|\bcc-|credit card|card number|card expiry|card expiration|\bcvc\b|\bcvv\b/i.test(node?.name || '');
}
export function hasProtected(snapshot) { return snapshot?.nodes?.some(protectedControl) || false; }
export function normalizeSnapshot(snapshot, selection) {
  if (!matchesSchema('browser-snapshot-result', snapshot)) throw new Error('invalid_snapshot');
  return { ...snapshot, nodes: snapshot.nodes.map(n => {
    const { value, ...safe } = n;
    // Only public select state is needed for idempotent row selection. Never
    // expose textbox values, and strip every protected control's value.
    return n.role === 'combobox' && !protectedControl(n)
      && typeof selection?.rowPrefix === 'string' && selection.rowPrefix.length > 0
      && n.name.startsWith(selection.rowPrefix) && typeof value === 'string'
      && value.length <= 256 && [selection.selected, selection.unselected].includes(value)
      ? { ...safe, selectionValue: value } : safe;
  }) };
}
export function uniqueControl(snapshot, name, role) {
  if (typeof name !== 'string' || !name.trim()) throw new Error('missing_target');
  const nodes = snapshot.nodes.filter(n => n.name.toLowerCase() === name.toLowerCase()
    && (!role || n.role === role) && n.interactive && !n.disabled && !protectedControl(n));
  if (nodes.length !== 1) throw new Error('ambiguous_or_missing_target');
  return nodes[0];
}
export function sensitiveControl(node) {
  return /\b(send|post|publish|submit|buy|pay|purchase|checkout|place order|book|transfer|delete|remove|archive|authorize|grant|sign in|approve|upload)\b/i.test(node?.name || '');
}
export function validateAct(act, snapshot) {
  if (!act || Object.keys(act).some(k => !['op', 'args'].includes(k)) || !Object.hasOwn(ARG_TYPES, act.op)
      || !matchesSchema(ARG_TYPES[act.op], act.args)) throw new Error('invalid_action');
  const { op, args } = act;
  if (op === 'browser.open') {
    const u = new URL(args.url);
    if (!['http:', 'https:'].includes(u.protocol) || u.username || u.password) throw new Error('disallowed_url');
  }
  if (op === 'browser.extract' && (!snapshot || snapshot.tab_id !== args.tab_id)) throw new Error('snapshot_required');
  if (['browser.batch', 'browser.commit'].includes(op)) {
    if (!snapshot || snapshot.tab_id !== args.tab_id || snapshot.nav_seq !== args.nav_seq) throw new Error('stale_snapshot');
    if (hasProtected(snapshot)) throw new Error('protected_control');
    for (const step of op === 'browser.batch' ? args.steps : [args.step]) {
      if (step.ref) {
        const node = snapshot.nodes.find(n => n.ref === step.ref);
        if (!node || node.disabled || !node.interactive || protectedControl(node)) throw new Error('invalid_target');
        if (op === 'browser.batch' && sensitiveControl(node)) throw new Error('sensitive_batch');
      }
      // Coordinates and unanchored keyboard events cannot be classified safely
      // from the public tree. Deliberately support a narrower safe skill subset.
      if (op === 'browser.batch' && !['click', 'hover', 'check', 'type', 'select', 'scroll', 'wait_for'].includes(step.kind)) throw new Error('unclassifiable_batch');
    }
  }
  return act;
}
export function act(op, args, mem = {}) { return { act: { op, args }, mem }; }
export function terminal(outcome, detail, data) {
  if (!OUTCOMES.includes(outcome)) throw new Error('invalid_outcome');
  return { outcome, detail, ...(data === undefined ? {} : { data }) };
}
export function snapshotAct(tab_id, mem) { return act('browser.snapshot', { tab_id, max_nodes: 512 }, mem); }
export function batchAct(snapshot, steps, mem) {
  return act('browser.batch', { tab_id: snapshot.tab_id, nav_seq: snapshot.nav_seq, steps }, mem);
}
export function commitAct(snapshot, target, summary, mem) {
  const node = uniqueControl(snapshot, target);
  return act('browser.commit', { tab_id: snapshot.tab_id, nav_seq: snapshot.nav_seq,
    step: { kind: 'click', ref: node.ref }, summary }, mem);
}
export function keepAct(tab_id, why, mem) { return act('browser.keep', { tab_id, why }, mem); }
export function waiting(tab_id, type, message, outcome = 'refused') {
  return keepAct(tab_id, 'waiting', { phase: 'waiting', outcome, prompt: { type, message } });
}
export function finishWaiting(mem) { return { ...terminal(mem.outcome || 'refused', 'user_action_required'), prompt: mem.prompt }; }
export function normalizeExtract(result, mode) {
  if (!matchesSchema('browser-extract-result', result)) throw new Error('invalid_extract');
  return { tab_id: result.tab_id, nav_seq: result.nav_seq, mode, text: result.text,
    truncated: result.truncated, ...(mode === 'article' ? {} : {
      rows: result.text === '' ? [] : result.text.split('\n').map(row => row.split('\t')),
    }) };
}
export function failedBatch(obs) {
  return obs.lastAct?.op === 'browser.batch' && (obs.error || obs.receipt?.stop !== 'done'
    || obs.receipt.completed !== obs.lastAct.args.steps.length);
}
export function initialPage(obs, mem, params) {
  if (!mem.phase) {
    if (params.tab_id !== undefined) return snapshotAct(params.tab_id, { phase: 'ready' });
    return act('browser.open', { url: params.url, task_label: params.taskLabel || 'Browser task' }, { phase: 'opened' });
  }
  if (mem.phase === 'opened') return snapshotAct(obs.snapshot.tab_id, { phase: 'ready' });
  return null;
}
