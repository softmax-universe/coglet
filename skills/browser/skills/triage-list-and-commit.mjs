// phrases: triage inbox; triage list; archive matching; delete matching; approve matching
import { initialPage, uniqueControl, batchAct, snapshotAct, commitAct, keepAct,
  terminal, waiting, finishWaiting, failedBatch } from '../_toolbox.mjs';

export default function triageListAndCommit(obs, mem = {}, params = {}) {
  const start = initialPage(obs, mem, params);
  if (start) return start;
  if (mem.phase === 'waiting') return finishWaiting(mem);
  if (mem.phase === 'kept') return terminal('completed', 'triage_committed');
  if (mem.phase === 'committed') return keepAct(obs.lastAct.args.tab_id, 'result', { phase: 'kept' });
  if (mem.phase === 'selected') {
    if (failedBatch(obs)) return snapshotAct(obs.snapshot.tab_id, { phase: 'halted' });
    return snapshotAct(obs.snapshot.tab_id, { phase: 'ready', pending: mem.pending });
  }
  if (mem.phase === 'halted') return waiting(obs.snapshot.tab_id, 'triage_barrier', 'Selection stopped. Review partial progress; the final action has not been committed.');
  if (mem.phase === 'ready') {
    if (typeof params.match !== 'string' || !params.match.trim() || typeof params.action !== 'string') return terminal('refused', 'explicit_filter_and_action_required');
    const selection = params.selection;
    // Native input checkboxes are exposed as textbox; even ARIA checkbox nodes
    // have no checked bit. MV3 `check` TOGGLES. Never guess initial state or claim
    // that the requested filter equals the actual selection at commit time.
    if (!selection || typeof selection.rowPrefix !== 'string' || !selection.rowPrefix
        || typeof selection.selected !== 'string' || !selection.selected
        || typeof selection.unselected !== 'string' || !selection.unselected
        || selection.selected === selection.unselected
        || typeof selection.countTemplate !== 'string' || !selection.countTemplate.includes('{count}')) {
      return waiting(obs.snapshot.tab_id, 'selection_state_unavailable', 'This list does not expose verifiable, idempotent selection. Select the matching rows directly, then explicitly request the final action with native confirmation.');
    }
    const rows = obs.snapshot.nodes.filter(n => n.name.startsWith(selection.rowPrefix) && n.role === 'combobox');
    if (!rows.length) return terminal('no_progress', 'no_observable_rows');
    for (const row of rows) uniqueControl(obs.snapshot, row.name, 'combobox');
    if (rows.some(n => !n.interactive || n.disabled || ![selection.selected, selection.unselected].includes(n.selectionValue))) {
      return waiting(obs.snapshot.tab_id, 'selection_state_unavailable', 'A row selection value is missing or unsupported. Review the list directly.');
    }
    const matches = rows.filter(n => n.name.toLowerCase().includes(params.match.toLowerCase()));
    if (!matches.length) return terminal('no_progress', 'no_matching_rows');
    const desired = n => matches.includes(n) ? selection.selected : selection.unselected;
    const pending = rows.filter(n => n.selectionValue !== desired(n));
    if (pending.length) {
      if (mem.pending !== undefined && pending.length >= mem.pending) {
        return waiting(obs.snapshot.tab_id, 'selection_no_progress', 'The host did not reflect selection changes. No final action will be committed.', 'no_progress');
      }
      const steps = pending.slice(0, 20).map(n => ({ kind: 'select',
        ref: uniqueControl(obs.snapshot, n.name, 'combobox').ref, option: desired(n) }));
      return batchAct(obs.snapshot, steps, { phase: 'selected', pending: pending.length });
    }
    // The page's global selection count also has to agree, excluding off-page or
    // pre-existing selections that would otherwise escape the visible row filter.
    const countLabel = selection.countTemplate.replace('{count}', String(matches.length));
    if (!obs.snapshot.nodes.some(n => n.name === countLabel && !n.interactive)) {
      return waiting(obs.snapshot.tab_id, 'selection_count_unverified', 'The global selection count could not be verified. Review the selected rows directly.');
    }
    return commitAct(obs.snapshot, params.action, params.summary || `${params.action} ${matches.length} matching rows`, { phase: 'committed' });
  }
  return terminal('no_progress', 'unknown_phase');
}
