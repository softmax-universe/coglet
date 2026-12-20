import { isDeepStrictEqual } from 'node:util';
import { randomUUID } from 'node:crypto';
import { untrusted } from './_toolbox.mjs';

// Closed capability profiles, not a pass-through NativeMCP proxy. Adapters in
// BabyBear normalize discovery to {items:[{id,...}]} and health to {summary}.
const profiles = {
  'asana.my_tasks': ['due', 'section'], 'asana.search': ['query'],
  'asana.task': ['id'], 'asana.create_task': ['name', 'notes', 'due_on', 'parent'],
  'asana.update_task': ['id', 'completed', 'due_on', 'notes', 'name'],
  'assets.search': ['query', 'from', 'to', 'person', 'kind', 'channel', 'limit'],
  'assets.recent': ['from', 'to', 'person', 'kind', 'channel', 'cursor'],
  'assets.get': ['id'], 'assets.show': ['id', 'on'],
  'ha.search': ['query'],
  'when': ['entity', 'to', 'then'],
  'watch.notify': ['title', 'body'], 'ios.haptics.play': ['style'],
  'email.pending_replies': [], 'email.search': ['query'], 'email.thread': ['id'],
  'email.send': ['thread_id', 'to', 'subject', 'body'],
  'messaging.search': ['query'], 'messaging.thread': ['id'],
  'messaging.send': ['thread_id', 'to', 'body'],
  'ios.health.read': ['type', 'start', 'end', 'limit'],
  'eight_sleep.snapshot': [], 'displays.list': [],
};
const aliases = Object.fromEntries([
  'asana_my_tasks', 'asana_search', 'asana_task', 'asana_create_task', 'asana_update_task',
  'assets_search', 'assets_recent', 'assets_get', 'assets_show', 'ha_search', 'watch_notify',
].map(name => [name, name.replace('_', '.')]).map(([a, b]) => [a, b]));
export const canonical = name => aliases[name] ?? name;
const writes = new Set(['asana.create_task', 'asana.update_task', 'assets.show', 'when',
  'watch.notify', 'ios.haptics.play', 'email.send', 'messaging.send']);
const sends = new Set(['email.send', 'messaging.send']);
const personal = tool => /^(asana|assets|email|messaging|eight_sleep)\./.test(tool) || tool === 'ios.health.read';
const discovery = {
  'asana.my_tasks': 'task', 'asana.search': 'task', 'assets.search': 'asset',
  'assets.recent': 'asset', 'ha.search': 'entity', 'email.search': 'email',
  'messaging.search': 'message', 'displays.list': 'display',
};
const references = {
  'asana.task': ['task', 'id'], 'asana.update_task': ['task', 'id'],
  'assets.get': ['asset', 'id'], 'assets.show': ['asset', 'id'],
  'when': ['entity', 'entity'], 'email.thread': ['email', 'id'],
  'messaging.thread': ['message', 'id'], 'email.send': ['email', 'thread_id'],
  'messaging.send': ['message', 'thread_id'],
};
const untrustedFields = new Set(['body', 'text', 'notes', 'comments', 'transcript', 'description', 'visible_text']);
class FenceError extends Error {
  constructor(code) { super(code); this.code = code; }
}
const refuse = code => { throw new FenceError(code); };
const copy = value => structuredClone(value);
function freeze(value) {
  if (value && typeof value === 'object') {
    Object.values(value).forEach(freeze);
    Object.freeze(value);
  }
  return value;
}
function wrap(value, source) {
  if (Array.isArray(value)) return value.map(v => wrap(v, source));
  if (!value || typeof value !== 'object') return value;
  return Object.fromEntries(Object.entries(value).map(([key, v]) =>
    [key, untrustedFields.has(key) ? untrusted(copy(v), source) : wrap(v, source)]));
}
function validate(tool, args) {
  if (!Object.hasOwn(profiles, tool)) refuse('capability_denied');
  if (!args || typeof args !== 'object' || Array.isArray(args) ||
      Object.keys(args).some(key => !profiles[tool].includes(key))) refuse('invalid_action');
  // JSON-only wire values; no undefined, functions, NaN, or wrapper-as-argument.
  const check = value => {
    if (typeof value === 'string' || typeof value === 'boolean' || value === null) return;
    if (typeof value === 'number' && Number.isFinite(value)) return;
    if (!value || typeof value !== 'object' || value.trust === 'untrusted') refuse('untrusted_instruction');
    Object.values(value).forEach(check);
  };
  check(args);
}
export function normalizeReceipt(tool, result) {
  const states = [result?.status, result?.state].filter(state => state !== undefined);
  if (result?.ok === false || states.some(state => ['failed', 'error', 'denied'].includes(state))) return 'failed';
  if (result?.suspended === true || states.some(state => ['queued', 'push', 'saved'].includes(state))) return 'queued';
  if (states.some(state => ['pending', 'running', 'scheduled'].includes(state))) return 'scheduled';
  // Conflicting or unrecognized fields can only reduce certainty, never
  // upgrade another field's acknowledgement into a completed measurement.
  if (states.some(state => !['completed', 'success', 'live', 'registered', 'sent'].includes(state))) return 'unknown';
  // A transition registration is never evidence that the transition fired.
  if (tool === 'when') return states.length && states.every(state => ['registered', 'completed', 'success'].includes(state)) ? 'scheduled' : 'unknown';
  if (sends.has(tool)) return states.includes('registered') ? 'unknown' : result?.delivered === true ? 'delivered' : states.includes('sent') ? 'sent' : 'unknown';
  return states.length && states.every(state => ['completed', 'success', 'live'].includes(state)) ? 'completed' : 'unknown';
}

/** Host-only authority context. Never construct it from skill memory/tool text.
 * Strategies are editable, trusted JS generators, not a hostile-JS sandbox.
 * A runtime isolation layer must keep arbitrary guest code away from the host.
 */
export function createEpisode({ surface, request, grants, call, maxSteps = 40 }) {
  const authority = freeze(copy({ surface, request, grants }));
  const seen = new Map();
  const historicalIds = new Set();
  const discoveries = [];
  const displayRows = new Map();
  const fetchedAssets = new Set();
  const pending = new Map();
  const approvalResults = new WeakSet();
  const effects = [];
  const usedIntents = new Set();
  let steps = 0;
  let ran = false;
  let closed = false;
  const owner = () => authority.surface?.audience === 'owner' && authority.request?.owner === true;
  const safeText = value => {
    let text = typeof value === 'string' ? value : '';
    for (const id of [...historicalIds].sort((a, b) => b.length - a.length)) {
      text = text.split(id).join('[private reference]');
    }
    // Also remove common opaque IDs that a strategy may have invented.
    return text.replace(/\b(?:[0-9a-f]{8}-[0-9a-f-]{27,}|\d{12,}|(?:sensor|binary_sensor|lock|switch)\.[\w]+)\b/gi, '[private reference]');
  };
  function rememberRedactionIds(value, key = '') {
    // Redaction is broader than authority: even detail reads, pending reply
    // rows and nested untrusted ID fields must not become spoken references.
    // None of these IDs enter `seen` or authorize an action.
    if (/^(id|ids|gid|.*_ids?)$/.test(key)) {
      if (typeof value === 'string' && value) historicalIds.add(value);
      if (Array.isArray(value)) for (const id of value) if (typeof id === 'string' && id) historicalIds.add(id);
    }
    if (value && typeof value === 'object') {
      for (const [childKey, child] of Object.entries(value)) rememberRedactionIds(child, childKey);
    }
  }
  function authorize(tool, args) {
    if (!writes.has(tool)) return;
    if (!owner() || authority.request.explicit !== true) refuse('owner_request_required');
    const ref = references[tool];
    const withoutRef = copy(args);
    if (ref) delete withoutRef[ref[1]];
    const intents = authority.request.effects ?? [];
    const index = intents.findIndex((intent, i) => {
      if (usedIntents.has(i) || canonical(intent.tool) !== tool || !isDeepStrictEqual(intent.args, withoutRef)) return false;
      // Dynamic references must be bound to the exact discovery selector, not
      // merely any object that happened to appear in the same episode.
      if (!ref) return true;
      const selector = seen.get(`${ref[0]}:${args[ref[1]]}`)?.find(source => isDeepStrictEqual(intent.selection, source));
      if (!selector) return false;
      const inventory = discoveries.findLast(row => isDeepStrictEqual(row.selection, selector));
      return isDeepStrictEqual(intent.selection, selector) && inventory?.ids.length === 1 && inventory.ids[0] === args[ref[1]];
    });
    if (index < 0) refuse('untrusted_instruction');
    usedIntents.add(index);
  }
  function gate(tool, args) {
    validate(tool, args);
    if (!authority.grants?.map(canonical).includes(tool)) refuse('capability_denied');
    if (personal(tool) && !owner()) refuse('scope_denied');
    const ref = references[tool];
    if (ref && (typeof args[ref[1]] !== 'string' || !seen.has(`${ref[0]}:${args[ref[1]]}`))) refuse('unobserved_id');
    if (tool === 'asana.create_task' && args.parent !== undefined &&
        (typeof args.parent !== 'string' || !seen.has(`task:${args.parent}`))) refuse('unobserved_id');
    if (tool === 'assets.show') {
      if (!fetchedAssets.has(args.id)) refuse('asset_not_fetched');
      if (!seen.has(`display:${args.on}`)) refuse('unobserved_id');
      const display = displayRows.get(args.on);
      if (display?.audience !== 'owner' || display.available !== true || display.locked === true ||
          display.headless === true || display.inMeeting === true) refuse('scope_denied');
    }
    if (tool === 'ios.health.read') {
      if (!['heartRate', 'restingHeartRate', 'steps'].includes(args.type) ||
          !Number.isSafeInteger(args.start) || !Number.isSafeInteger(args.end) || args.start < 0 || args.end <= args.start) refuse('invalid_window');
      args.start = Math.max(args.start, args.end - 31 * 86400);
    }
    if (tool === 'when') {
      if (typeof args.to !== 'string' || !['watch.notify', 'ios.haptics.play'].includes(canonical(args.then?.tool))) refuse('invalid_action');
      const nested = canonical(args.then.tool);
      validate(nested, args.then.args);
      if (!authority.grants?.map(canonical).includes(nested)) refuse('capability_denied');
      if (authority.request.watchRequested !== true) refuse('owner_request_required');
      // Nested effect is part of the exact when intent, not independently run
      // now. BabyBear's adapter owns durable transition execution and rechecks.
    }
    if (['watch.notify', 'ios.haptics.play'].includes(tool) && authority.request?.watchRequested !== true) refuse('owner_request_required');
  }
  async function dispatch(tool, args) {
    let result;
    if (tool === 'assets.get') fetchedAssets.delete(args.id);
    try { result = copy(await call(tool, copy(args))); }
    catch { refuse(writes.has(tool) ? 'outcome_unknown' : 'tool_unavailable'); }
    if (!result || typeof result !== 'object' || Array.isArray(result) ||
        ['ok', 'suspended'].some(key => Object.hasOwn(result, key) && typeof result[key] !== 'boolean')) refuse('invalid_result');
    rememberRedactionIds(result);
    if (normalizeReceipt(tool, result) === 'failed') refuse('tool_failed');
    if (discovery[tool]) {
      // A partial/pending discovery response is not an observed ID inventory.
      if (!Array.isArray(result?.items)) refuse('invalid_result');
      if (result.suspended === true || ((Object.hasOwn(result, 'status') || Object.hasOwn(result, 'state')) &&
          normalizeReceipt(tool, result) !== 'completed')) refuse('tool_pending');
      const selector = { tool, args: copy(args) };
      // A refreshed inventory replaces, rather than accumulates, that selector's
      // observations. In particular, a missing display is not still eligible.
      for (const [key, sources] of seen) {
        const remaining = sources.filter(source => !isDeepStrictEqual(source, selector));
        if (remaining.length === 0) {
          seen.delete(key);
          if (discovery[tool] === 'asset') fetchedAssets.delete(key.slice('asset:'.length));
        } else seen.set(key, remaining);
      }
      if (tool === 'displays.list') displayRows.clear();
      for (const item of result.items) {
        if (typeof item?.id !== 'string' || !item.id) refuse('invalid_result');
        const key = `${discovery[tool]}:${item.id}`;
        seen.set(key, [...(seen.get(key) ?? []), copy(selector)]);
        historicalIds.add(item.id);
        if (tool === 'displays.list') displayRows.set(item.id, copy(item));
      }
      discoveries.push({ selection: { tool, args: copy(args) }, ids: [...new Set(result.items.map(item => item.id))] });
    }
    if (tool === 'assets.get' && normalizeReceipt(tool, result) === 'completed') fetchedAssets.add(args.id);
    let status = normalizeReceipt(tool, result);
    if (tool === 'email.pending_replies' && Array.isArray(result?.items) &&
        !Object.hasOwn(result, 'status') && !Object.hasOwn(result, 'state') && result.suspended !== true) status = 'completed';
    if (tool === 'email.pending_replies' && status === 'completed' &&
        (!Array.isArray(result.items) || result.items.some(item => typeof item?.id !== 'string' || !item.id))) refuse('invalid_result');
    if (writes.has(tool)) effects.push({ tool, status, registered: tool === 'when' &&
      [result?.status, result?.state].filter(state => state !== undefined).length > 0 &&
      [result?.status, result?.state].filter(state => state !== undefined).every(state => ['registered', 'completed', 'success'].includes(state)) && status === 'scheduled' });
    if (['ios.health.read', 'eight_sleep.snapshot', 'assets.get', 'email.pending_replies'].includes(tool) && status !== 'completed') {
      // Pending data is not a measurement or a retrieved file. Withhold stale
      // payloads even from an errant editable strategy, not just from speech.
      return freeze({ status: result?.status, state: result?.state, suspended: result?.suspended, receipt: { status } });
    }
    return freeze({ ...wrap(result, tool), receipt: { status } });
  }
  async function perform(action) {
    if (++steps > maxSteps || closed) refuse('episode_closed');
    const tool = canonical(action?.tool);
    const args = copy(action?.args ?? {});
    gate(tool, args);
    authorize(tool, args);
    if (sends.has(tool)) {
      const id = randomUUID();
      pending.set(id, freeze({ tool, args: copy(args) }));
      const staged = freeze({ status: 'awaiting_approval', approvalId: id, draft: copy(args) });
      approvalResults.add(staged);
      return staged;
    }
    return dispatch(tool, args);
  }
  function finish(value) {
    const last = effects.at(-1);
    // Receipt reporting is runner-owned; a strategy cannot turn a queued
    // haptic into "you felt it", nor a pending display into "you saw it".
    if (last) {
      const spoken = last.tool === 'when' ? (last.status === 'scheduled'
        ? (last.registered ? 'The wrist notification is scheduled; no tap is confirmed.'
          : 'The transition watch setup is scheduled; registration and any tap are unconfirmed.') : last.status === 'queued'
          ? 'The transition watch setup is queued; registration and any tap are unconfirmed.'
          : 'The transition watch setup is unconfirmed; no tap is confirmed.')
        : last.tool === 'assets.show' ? (last.status === 'completed' ? 'The asset is displayed.' : 'The display request is queued or unconfirmed.')
        : ['watch.notify', 'ios.haptics.play'].includes(last.tool) ? (last.status === 'unknown'
          ? 'The wrist request outcome is unconfirmed; no tap is confirmed.'
          : `The wrist request is ${last.status}; no tap is confirmed.`)
        : sends.has(last.tool) ? (last.status === 'delivered' ? 'The reply was delivered.' : last.status === 'sent' ? 'The reply was sent; delivery is unconfirmed.' : 'Reply delivery is queued or unconfirmed.')
        : last.status === 'completed' ? 'The requested task change is complete.' : 'The task change is queued or unconfirmed.';
      const partial = value?.status === 'partial';
      // Task triage describes observed work, not a pod/watch receipt. Preserve
      // its redacted summary alongside the authoritative task-write outcome.
      // Never append strategy speech to a display/send/wrist effect (or a
      // mixed episode), where it could contradict delivery/receipt semantics.
      const taskSummary = effects.every(effect => effect.tool.startsWith('asana.')) ? safeText(value?.spoken) : '';
      return { status: partial && last.status === 'completed' ? 'partial' : last.status,
        spoken: taskSummary ? `${spoken} ${taskSummary}` : partial ? `${spoken} Some requested reads remain queued or unavailable.` : spoken };
    }
    if (value?.status === 'awaiting_approval') refuse('invalid_result');
    return { status: value?.status ?? 'completed', spoken: safeText(value?.spoken ?? '') };
  }
  return Object.freeze({
    async run(skill, observation = {}, memory = {}) {
      if (ran || closed) return { status: 'episode_closed', spoken: '' };
      ran = true;
      // All five companion strategies contain private material. Refuse before
      // passing observations/memory to them on a shared or unauthenticated surface.
      if (!owner()) { closed = true; return { status: 'scope_denied', spoken: 'Use your private owner session for this request.' }; }
      const obs = freeze({ ...copy(observation), surface: copy(authority.surface), request: copy(authority.request) });
      try {
        const generator = skill(obs, freeze(copy(memory)));
        let step = generator.next();
        while (!step.done) {
          const result = await perform(step.value);
          if (approvalResults.has(result)) {
            generator.return?.();
            return { ...result, spoken: 'Draft ready. Please approve this exact reply before it is sent.' };
          }
          step = generator.next(result);
        }
        closed = true;
        return finish(step.value);
      } catch (error) {
        closed = true;
        return { status: error instanceof FenceError ? error.code : 'skill_failed', spoken: 'The request could not be completed safely.' };
      }
    },
    async approve({ approvalId, surface: currentSurface, owner: confirmedOwner, explicit }) {
      // The trusted adapter must authenticate this new interaction. No approval
      // bit supplied by a strategy or stored in mem is ever consulted.
      if (closed || currentSurface?.audience !== 'owner' || confirmedOwner !== true || explicit !== true) return { status: 'approval_denied', spoken: '' };
      const action = pending.get(approvalId);
      if (!action) return { status: 'approval_denied', spoken: '' };
      // Consume before awaiting transport: concurrent/repeated approvals never resend.
      pending.delete(approvalId);
      closed = true;
      try {
        gate(action.tool, copy(action.args));
        await dispatch(action.tool, action.args);
        return finish();
      } catch (error) {
        return { status: error instanceof FenceError ? error.code : 'outcome_unknown', spoken: 'Reply delivery is unconfirmed; do not retry automatically.' };
      }
    },
    cancel() { closed = true; pending.clear(); },
  });
}
