import { OUTCOMES, RESULT_TYPES, hasProtected, matchesSchema, normalizeExtract,
  normalizeSnapshot, terminal, validateAct } from './_toolbox.mjs';

function unwrap(raw) {
  if (raw?.kind === 'browser.stopped') return { stopped: raw.payload?.reason };
  if (raw?.kind === 'action.outcome') raw = raw.payload;
  if (raw?.status === 'succeeded') return { result: raw.result };
  if (['failed', 'cancelled', 'expired'].includes(raw?.status)) return { error: raw.error?.code || 'invalid_receipt' };
  if (raw?.error) return { error: raw.error.code || 'invalid_receipt' };
  return { result: raw };
}
const errorOutcome = code => ({ unauthenticated: 'credential_rejected',
  credential_rejected: 'credential_rejected', unavailable: 'inference_unavailable',
  inference_unavailable: 'inference_unavailable', resource_exhausted: 'budget_exhausted',
  cancelled: 'stopped_by_user', deadline_exceeded: 'budget_exhausted' })[code] || 'refused';

/**
 * Deterministic, sequential adapter runner. transport({op,args}, {signal}) must
 * resolve only the correlated FINAL host outcome, never action.accept. Native
 * task.begin/end, grants, origin policy and unconditional commit consent remain
 * host responsibilities. No page code, network or inference is run here.
 */
export async function runSkill({ skill, params = {}, transport, capabilities = [],
  maxOperations = 100, maxRepeated = 3, signal, health = {} } = {}) {
  const operations = [], results = [];
  let obs = { snapshot: null, receipt: null, error: null, lastAct: null }, mem = {};
  let repeated = 0, previous = '';
  let unresolvedBarrier = false;
  const finish = (outcome, detail, extra = {}) => ({ ...terminal(outcome, detail), operations, results, ...extra });
  const stopped = () => signal?.aborted;
  if (stopped()) return finish('stopped_by_user', 'user_stop');
  if (typeof skill !== 'function' || typeof transport !== 'function'
      || !Number.isSafeInteger(maxOperations) || maxOperations < 0
      || !Number.isSafeInteger(maxRepeated) || maxRepeated < 1
      || !Array.isArray(capabilities) || capabilities.some(c => typeof c !== 'string')
      || !health || typeof health !== 'object' || Array.isArray(health)) return finish('refused', 'invalid_runner_options');
  if (health.inference === 'credential_rejected') return finish('credential_rejected', 'inference_route_rejected', { route: health.route });
  if (health.inference === 'unavailable') return finish('inference_unavailable', 'inference_route_unavailable', { route: health.route });
  if (!capabilities.includes('browser.control')) return finish('refused', 'capability_missing:browser.control');
  if (maxOperations === 0) return finish('budget_exhausted', 'operation_budget');

  async function dispatch(action) {
    if (stopped()) return { error: 'cancelled' };
    operations.push({ op: action.op }); // Never persist field values or raw errors.
    let reply;
    try { reply = unwrap(await transport(structuredClone(action), { signal })); }
    catch (e) { reply = { error: typeof e?.code === 'string' ? e.code : 'unavailable' }; }
    if (stopped()) return { error: 'cancelled' };
    if (reply.stopped) return { error: reply.stopped === 'user_toolbar_stop' ? 'cancelled' : 'unavailable' };
    if (reply.error) return reply;
    if (!matchesSchema(RESULT_TYPES[action.op], reply.result)) return { error: 'invalid_receipt' };
    const r = reply.result;
    if (action.args.tab_id !== undefined && r.tab_id !== undefined && action.args.tab_id !== r.tab_id) return { error: 'mismatched_tab' };
    if (r.nav_seq !== undefined && action.args.nav_seq !== undefined && r.nav_seq < action.args.nav_seq) return { error: 'stale_receipt' };
    return reply;
  }

  for (;;) {
    if (stopped()) return finish('stopped_by_user', 'user_stop');
    // Unconditionally retain before any next strategy invocation sees a protected
    // tree, including open snapshots and partial batch receipts. One safety keep
    // is allowed beyond the work budget; it never performs a page effect.
    if (hasProtected(obs.snapshot) || obs.snapshot?.truncated) {
      const credential = hasProtected(obs.snapshot);
      const action = { op: 'browser.keep', args: { tab_id: obs.snapshot.tab_id, why: 'waiting' } };
      const retained = await dispatch(action);
      const outcome = retained.error ? errorOutcome(retained.error) : 'refused';
      return finish(outcome, retained.error ? 'handoff_retention_failed' : 'user_action_required', {
        prompt: credential
          ? { type: 'credential_handoff', message: 'Enter credentials, verification or payment details directly in the retained browser tab. Automation will not read or fill them.' }
          : { type: 'snapshot_truncated', message: 'The control snapshot is incomplete. Narrow the page before resuming automation.' },
        retained: !retained.error,
      });
    }
    let next;
    try { next = skill(structuredClone(obs), structuredClone(mem), structuredClone(params)); }
    catch { return finish('refused', 'invalid_strategy_or_target'); }
    if (!next || typeof next !== 'object') return finish('no_progress', 'strategy_emitted_nothing');
    if (next.outcome) {
      if (!OUTCOMES.includes(next.outcome) || next.act) return finish('refused', 'invalid_strategy_outcome');
      if (next.outcome === 'completed' && operations.length === 0) return finish('no_progress', 'zero_operations');
      if (next.outcome === 'completed' && (unresolvedBarrier || obs.error || (obs.lastAct?.op === 'browser.batch'
          && (obs.receipt?.stop !== 'done' || obs.receipt.completed !== obs.lastAct.args.steps.length)))) {
        return finish('refused', 'unresolved_host_barrier');
      }
      return finish(next.outcome, next.detail, { ...(next.data === undefined ? {} : { data: next.data }),
        ...(next.prompt ? { prompt: next.prompt } : {}) });
    }
    if (operations.length >= maxOperations) return finish('budget_exhausted', 'operation_budget');
    let action;
    try { action = validateAct(next.act, obs.snapshot); }
    catch { return finish('refused', 'invalid_or_unsafe_action'); }
    const capability = action.op === 'browser.commit' ? 'browser.sensitive' : 'browser.control';
    if (!capabilities.includes(capability)) return finish('refused', `capability_missing:${capability}`);
    const fingerprint = JSON.stringify([action, obs.snapshot], (_, v) => typeof v === 'bigint' ? `${v}n` : v);
    repeated = fingerprint === previous ? repeated + 1 : 1;
    previous = fingerprint;
    if (repeated > maxRepeated) return finish('no_progress', 'repeated_action');
    mem = next.mem || {};
    const reply = await dispatch(action);
    obs = { ...obs, lastAct: action, receipt: null, error: reply.error || null };
    if (reply.error) {
      // Permission barriers are observations, NOT permission to retry or silently
      // upgrade. Only a recovery phase with explicit final-action intent may act.
      if (action.op === 'browser.batch' && ['permission_denied', 'conflict'].includes(reply.error)) {
        unresolvedBarrier = true;
        continue;
      }
      return finish(errorOutcome(reply.error), `host_${reply.error}`);
    }
    const r = reply.result;
    obs.receipt = r;
    try {
      if (['browser.open', 'browser.snapshot'].includes(action.op)) {
        obs.snapshot = normalizeSnapshot(r, params.selection);
        obs.receipt = obs.snapshot;
      }
      if (action.op === 'browser.batch') {
        if (r.completed > action.args.steps.length || r.snapshot.tab_id !== r.tab_id || r.snapshot.nav_seq !== r.nav_seq) return finish('refused', 'invalid_batch_receipt');
        obs.snapshot = normalizeSnapshot(r.snapshot, params.selection);
        obs.receipt = { ...r, snapshot: obs.snapshot };
        if (['error', 'dialog'].includes(r.stop) || (r.stop === 'done' && r.completed !== action.args.steps.length)) unresolvedBarrier = true;
        // A later unrelated successful batch cannot erase a refusal/dialog.
        // Only a separately audited commit resolves an escalated barrier.
      }
      if (action.op === 'browser.extract') {
        if (!obs.snapshot || r.tab_id !== obs.snapshot.tab_id || r.nav_seq !== obs.snapshot.nav_seq) return finish('refused', 'extract_navigation_changed');
        results.push(normalizeExtract(r, action.args.mode));
      }
      if (action.op === 'browser.commit') {
        obs.snapshot = null; // No pre-commit refs survive.
        unresolvedBarrier = false;
      }
    } catch { return finish('refused', 'invalid_host_observation'); }
  }
}
