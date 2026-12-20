// phrases: fill form safely; fill form
import { initialPage, uniqueControl, batchAct, snapshotAct, commitAct, keepAct,
  terminal, waiting, finishWaiting, failedBatch, protectedControl } from '../_toolbox.mjs';

export default function fillFormSafely(obs, mem = {}, params = {}) {
  const start = initialPage(obs, mem, params);
  if (start) return start;
  if (mem.phase === 'waiting') return finishWaiting(mem);
  if (mem.phase === 'kept') return terminal('completed', params.submit ? 'form_submitted' : 'form_staged');
  if (mem.phase === 'committed') return keepAct(obs.lastAct.args.tab_id, 'result', { phase: 'kept' });
  if (mem.phase === 'filled') {
    if (failedBatch(obs)) return snapshotAct(obs.snapshot.tab_id, { phase: 'halted' });
    return snapshotAct(obs.snapshot.tab_id, { phase: 'ready', offset: mem.offset });
  }
  if (mem.phase === 'halted') return waiting(obs.snapshot.tab_id, 'form_barrier', 'Form filling stopped. Review partial progress in the retained tab; no steps were replayed.');
  if (mem.phase === 'ready') {
    if (!Array.isArray(params.fields) || !params.fields.length || params.fields.length > 100) return terminal('refused', 'invalid_fields');
    // Preflight ALL fields before admitting even the first non-sensitive fill.
    if (params.fields.some(f => protectedControl({ name: f.name }))) return waiting(obs.snapshot.tab_id, 'credential_handoff', 'Enter credential, verification or payment fields directly in the browser.');
    if (params.fields.some(f => typeof f.value === 'boolean'
        || obs.snapshot.nodes.some(n => n.name === f.name && n.role === 'checkbox'))) {
      return waiting(obs.snapshot.tab_id, 'selection_state_unavailable', 'Set checkbox or radio fields directly. The public snapshot does not expose checked state and the host check step toggles it.');
    }
    const offset = mem.offset || 0;
    const fields = params.fields.slice(offset, offset + 20);
    if (fields.length) {
      const steps = fields.map(f => {
        const n = uniqueControl(obs.snapshot, f.name);
        if (!['textbox', 'combobox', 'searchbox'].includes(n.role)) throw new Error('not_a_field');
        if (typeof f.value !== 'string') throw new Error('invalid_field_value');
        return n.role === 'combobox' ? { kind: 'select', ref: n.ref, option: f.value }
          : { kind: 'type', ref: n.ref, text: f.value };
      });
      return batchAct(obs.snapshot, steps, { phase: 'filled', offset: offset + fields.length });
    }
    if (params.submit) return commitAct(obs.snapshot, params.submit, params.summary || `Submit form using ${params.submit}`, { phase: 'committed' });
    return keepAct(obs.snapshot.tab_id, 'result', { phase: 'kept' });
  }
  return terminal('no_progress', 'unknown_phase');
}
