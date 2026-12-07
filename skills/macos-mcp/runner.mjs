import { CatalogBudget, Work, TYPES, wire, matches, supported, digest, publicOnly, scriptMatches, excluded, protectedUI } from './_toolbox.mjs';

const outcomes = new Set(['completed', 'refused', 'stopped_by_user', 'budget_exhausted', 'no_progress']);
function unwrap(raw) {
  if (raw?.escape_pressed || raw?.stopped_by_user) return { error: 'stopped_by_user' };
  if (raw?.kind === 'macos.interrupted') return { error: 'stopped_by_user' };
  if (raw?.kind === 'mcp.catalog_changed') return { error: 'catalog_changed' };
  if (raw?.kind === 'action.outcome') return unwrap(raw.payload);
  if (raw?.status === 'succeeded') return { result: raw.result };
  if (raw?.status || raw?.error || raw?.escape_pressed || raw?.stopped_by_user) {
    const code = raw?.error?.code || raw?.status;
    return { error: ['cancelled', 'stopped_by_user', 'escape_pressed'].includes(code)
      || raw?.escape_pressed || raw?.stopped_by_user ? 'stopped_by_user' : 'host_refused' };
  }
  return { result: raw };
}

/** Trusted final-outcome transport and hostPolicy are embedding inputs, never
 * guest params. See README for route evidence, schema pins and consent custody. */
export async function runSkill({ skill, params = {}, transport, capabilities = [],
  hostPolicy, schemas = [], inspectUI, signal, maxOperations = 32,
  catalogLimits, workLimits } = {}) {
  const operations = [], results = [];
  const finish = (outcome, detail) => ({ outcome, detail, operations: [...operations], results: structuredClone(results) });
  const stop = () => signal?.aborted;
  let policy, pinnedSchemas, catalogBudget;
  try {
    catalogBudget = new CatalogBudget(catalogLimits);
    // Bound schema text before copying or later JSON.parse expansion, too.
    catalogBudget.reserve(schemas);
    policy = structuredClone(hostPolicy); pinnedSchemas = structuredClone(schemas);
    new Work(workLimits); // Validate trusted embedding options before transport.
  } catch (e) { return finish('refused', e?.message === 'resource_exhausted'
    ? 'resource_exhausted' : 'invalid_host_context'); }
  if (stop()) return finish('stopped_by_user', 'user_stop');
  if (typeof skill !== 'function' || typeof transport !== 'function' || !Array.isArray(capabilities)
      || !Number.isSafeInteger(maxOperations) || maxOperations < 0 || maxOperations > 256
      || !Array.isArray(pinnedSchemas)) return finish('refused', 'invalid_runner_options');

  async function dispatch(op, args) {
    if (stop()) throw new Error('stopped_by_user');
    if (operations.length >= maxOperations) throw new Error('budget_exhausted');
    if (!TYPES[op] || !wire(TYPES[op][0], args)) throw new Error('invalid_action');
    if (!capabilities.includes(TYPES[op][2])) throw new Error('capability_missing');
    operations.push(op); // No args, credentials, output, or raw host errors in logs.
    let raw;
    try { raw = await transport(structuredClone({ op, args }), { signal }); }
    catch (e) { throw new Error(stop() || ['cancelled', 'stopped_by_user', 'escape_pressed'].includes(e?.code)
      ? 'stopped_by_user' : 'transport_failed'); }
    if (stop()) throw new Error('stopped_by_user');
    const reply = unwrap(raw);
    if (reply.error) throw new Error(reply.error);
    if (op === 'mcp.catalog') {
      catalogBudget.reserve(reply.result, {
        cursor: typeof reply.result?.next_cursor === 'string' ? reply.result.next_cursor : undefined,
        // Reserve the projected server/tool path slots before populating tools.
        projectedNodes: Array.isArray(reply.result?.tools) ? reply.result.tools.length * 2 : 0,
      });
    }
    if (!wire(TYPES[op][1], reply.result)) throw new Error('invalid_receipt');
    const r = structuredClone(reply.result);
    if (op.startsWith('mcp.') && op !== 'mcp.catalog') {
      if (r.is_error || Buffer.byteLength(r.result_json) > 65536) throw new Error('tool_failed');
    }
    if (op === 'macos.script' && (r.exit_status !== 0 || r.truncated)) throw new Error('script_failed');
    return r;
  }

  try {
    // Complete, single-revision discovery is mandatory even for the fallback
    // strategies. Missing pages cannot be mistaken for absent typed capability.
    const tools = [], cursors = new Set();
    let cursor, revision;
    do {
      const page = await dispatch('mcp.catalog', { limit: 64, ...(cursor ? { cursor } : {}) });
      if (revision !== undefined && revision !== page.revision) throw new Error('catalog_changed');
      revision = page.revision;
      for (const tool of page.tools) {
        if (tools.some(t => t.server === tool.server && t.tool === tool.tool)) throw new Error('duplicate_tool');
        if ((tool.effect === 'read' && tool.approval !== 'none')
            || (tool.effect === 'write' && tool.approval !== 'person')) throw new Error('unsafe_manifest');
        tools.push(tool);
      }
      cursor = page.next_cursor;
      if (cursor && cursors.has(cursor)) throw new Error('catalog_cursor_loop');
      if (cursor) cursors.add(cursor);
    } while (cursor);

    let obs = { catalog: { revision, tools }, receipt: null, lastAct: null }, mem = {};
    const successfulReads = [];
    let effects = 0;
    function fallback() {
      if (!policy || policy.complete !== true || typeof policy.intent !== 'string' || !policy.intent
          || !Array.isArray(policy.tools) || !Array.isArray(policy.scripts)
          || typeof policy.otherAdapter !== 'boolean' || excluded(policy.target_bundle_id)) throw new Error('route_evidence_required');
      if (policy.otherAdapter || policy.tools.length) throw new Error('prefer_typed_adapter');
      // tools[] describes semantic coverage, including unavailable/denied tools.
      // A refused read or missing grant never authorizes a UI downgrade.
    }
    for (;;) {
      if (stop()) throw new Error('stopped_by_user');
      const next = skill(structuredClone(obs), structuredClone(mem), structuredClone(params));
      if (!next || typeof next !== 'object') throw new Error('no_progress');
      if (next.outcome) {
        if (!outcomes.has(next.outcome) || next.act) throw new Error('invalid_strategy_outcome');
        return finish(next.outcome === 'completed' && effects === 0 ? 'no_progress' : next.outcome,
          next.outcome === 'completed' && effects === 0 ? 'zero_work_operations' : 'strategy_finished');
      }
      const action = next.act;
      if (!action || Object.keys(action).some(k => !['op', 'args'].includes(k))
          || !TYPES[action.op] || action.op === 'mcp.catalog' || !wire(TYPES[action.op][0], action.args)
          || !publicOnly(action.args)) throw new Error('invalid_or_unsafe_action');
      const { op, args } = action;
      if (op === 'mcp.call' || op === 'mcp.write_call') {
        const tool = tools.find(t => t.server === args.server && t.tool === args.tool);
        if (!tool || !args.account || !tool.accounts.includes(args.account)) throw new Error('unpinned_tool_or_account');
        if (tool.effect !== (op === 'mcp.call' ? 'read' : 'write')) throw new Error('effect_mismatch');
        const definitions = pinnedSchemas.filter(s => s.server === args.server && s.tool === args.tool);
        if (definitions.length !== 1 || typeof definitions[0].schema_json !== 'string'
            || digest(definitions[0].schema_json) !== tool.schema_sha256) throw new Error('schema_pin_mismatch');
        const schema = JSON.parse(definitions[0].schema_json), value = JSON.parse(args.args_json);
        catalogBudget.reserve(schema);
        const work = new Work(workLimits);
        if (Buffer.byteLength(args.args_json) > 65536 || !publicOnly(value) || !supported(schema, 0, work)
            || !matches(schema, value, schema, 0, work)) {
          throw new Error(work.exhausted ? 'resource_exhausted' : 'invalid_tool_args');
        }
        if (op === 'mcp.write_call') {
          if (effects > successfulReads.length || !successfulReads.some(r => r.server === args.server && r.account === args.account)) throw new Error('read_before_write_required');
        }
      } else {
        fallback();
        if (op === 'macos.script') {
          const pins = policy.scripts.filter(s => scriptMatches(s, args));
          if (pins.length !== 1 || !/^[0-9a-f]{64}$/.test(pins[0].sha256)) throw new Error('script_pin_required');
          if (args.kind === 'applescript' && args.target_bundle_id !== policy.target_bundle_id) throw new Error('target_mismatch');
          // ADR-0049 S5b: names alone do not pin effects; Shortcuts are currently
          // unavailable. Do not silently downgrade a deferred Shortcut to GUI.
          if (args.kind === 'shortcut') throw new Error('shortcuts_deferred');
        } else {
          if (policy.scripts.length) throw new Error('prefer_allowlisted_script');
          if (args.target_bundle_id !== policy.target_bundle_id || typeof inspectUI !== 'function') throw new Error('ui_evidence_required');
          const ui = await inspectUI(args.target_bundle_id, { signal });
          if (stop() || ui?.escape_pressed || ui?.stopped_by_user) throw new Error('stopped_by_user');
          if (ui?.target_bundle_id !== args.target_bundle_id || protectedUI(ui)) throw new Error('credential_handoff');
        }
      }
      if (effects > successfulReads.length) throw new Error('single_effect_only');
      const receipt = await dispatch(op, args);
      results.push({ op, receipt }); // Already scrubbed by the trusted host.
      effects++;
      if (op === 'mcp.call') successfulReads.push({ server: args.server, account: args.account });
      mem = structuredClone(next.mem || {});
      obs = { ...obs, receipt, lastAct: action };
    }
  } catch (e) {
    const code = e?.message;
    const outcome = ['stopped_by_user', 'budget_exhausted', 'no_progress'].includes(code) ? code : 'refused';
    // Do not leak exception text from a strategy, schema, transport or UI probe.
    const details = new Set(['resource_exhausted', 'catalog_changed', 'duplicate_tool', 'unsafe_manifest', 'catalog_cursor_loop',
      'capability_missing', 'invalid_receipt', 'tool_failed', 'script_failed', 'host_refused',
      'route_evidence_required', 'prefer_typed_adapter', 'prefer_allowlisted_script', 'script_pin_required',
      'shortcuts_deferred', 'credential_handoff', 'read_before_write_required', 'schema_pin_mismatch',
      'effect_mismatch', 'unpinned_tool_or_account', 'invalid_tool_args', 'single_effect_only']);
    return finish(outcome, details.has(code) ? code : outcome === 'refused' ? 'invalid_or_unsafe_action' : code);
  }
}
