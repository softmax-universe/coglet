// phrases: recover browser barrier; recover browser dialog; recover navigation
import { snapshotAct, uniqueControl, batchAct, commitAct, keepAct, terminal,
  waiting, finishWaiting, sensitiveControl } from '../_toolbox.mjs';

export default function recoverBarrierOrDialog(obs, mem = {}, params = {}) {
  if (!mem.phase) {
    if (!['dialog', 'navigated', 'permission_denied', 'conflict', 'error'].includes(params.stop)) return terminal('refused', 'unsupported_recovery');
    return snapshotAct(params.tab_id, { phase: 'refreshed' });
  }
  if (mem.phase === 'waiting') return finishWaiting(mem);
  if (mem.phase === 'kept') return terminal('completed', 'recovery_complete');
  if (mem.phase === 'committed') return keepAct(obs.lastAct.args.tab_id, 'result', { phase: 'kept' });
  if (mem.phase === 'reanchored') {
    if (obs.error || obs.receipt.stop !== 'done' || obs.receipt.completed !== 1) return waiting(obs.snapshot.tab_id, 'recovery_halted', 'Recovery stopped. No automatic replay or consent escalation will occur.');
    return keepAct(obs.snapshot.tab_id, 'result', { phase: 'kept' });
  }
  if (mem.phase === 'refreshed') {
    if (params.stop === 'dialog') {
      // Dialog acceptance is not implemented by all hosts. Keep it for the user;
      // never pretend a snapshot or diagnostic marker dismissed a native dialog.
      return waiting(obs.snapshot.tab_id, 'dialog_handoff', 'Resolve the browser dialog directly, then resume with a fresh snapshot.');
    }
    if (params.commitTarget && params.summary) return commitAct(obs.snapshot, params.commitTarget, params.summary, { phase: 'committed' });
    if (params.stop === 'navigated' && params.resumeTarget) {
      const node = uniqueControl(obs.snapshot, params.resumeTarget);
      if (sensitiveControl(node)) return waiting(obs.snapshot.tab_id, 'sensitive_action_required', 'Request this final action explicitly with a summary for native confirmation.');
      return batchAct(obs.snapshot, [{ kind: 'click', ref: node.ref }], { phase: 'reanchored' });
    }
    return waiting(obs.snapshot.tab_id, 'barrier_handoff', 'The host barrier stopped automation. Review the retained page or explicitly request one final action with native confirmation.');
  }
  return terminal('no_progress', 'unknown_phase');
}
