import assert from 'node:assert/strict';
import { matchesSchema, validateAct } from '../_toolbox.mjs';

export const control = (ref, role, name, extra = {}) => ({ ref, role, name,
  interactive: true, disabled: false, ...extra });
export const snapshot = (nodes = [], extra = {}) => ({ tab_id: 7, nav_seq: 1,
  url: 'https://example.test/', title: 'Fixture', nodes, truncated: false, ...extra });
export const capabilities = ['browser.control', 'browser.sensitive'];

// Offline model of the PUBLIC Softmax host contract, not its private MV3 nonce
// protocol. Host consent is represented only by commit receipt success/refusal.
export function host({ nodes = [], intercept, snapshots, envelope = false } = {}) {
  const calls = [];
  let current = snapshot(nodes), nextTab = 7, snapIndex = 0;
  const transport = async action => {
    calls.push(structuredClone(action));
    validateAct(action, current);
    if (intercept) {
      const overridden = await intercept(action, current, calls);
      if (overridden !== undefined) {
        const r = overridden?.status === 'succeeded' ? overridden.result : overridden;
        if (r?.snapshot) current = structuredClone(r.snapshot);
        else if (r?.nodes) current = structuredClone(r);
        return overridden;
      }
    }
    const { op, args } = action;
    let result;
    if (op === 'browser.open') {
      current = snapshot(nodes, { tab_id: nextTab++, url: args.url });
      result = current;
    } else if (op === 'browser.snapshot') {
      current = snapshots?.[snapIndex++] || current;
      assert.equal(args.tab_id, current.tab_id);
      result = current;
    } else if (op === 'browser.extract') result = { tab_id: current.tab_id, nav_seq: current.nav_seq,
      text: args.mode === 'article' ? 'Public article' : 'Name\tPrice\nWidget\t10', truncated: false };
    else if (op === 'browser.batch') result = { tab_id: current.tab_id, nav_seq: current.nav_seq,
      completed: args.steps.length, stop: 'done', snapshot: current };
    else if (op === 'browser.commit') result = { tab_id: current.tab_id, nav_seq: ++current.nav_seq, url: current.url };
    else result = {};
    assert.equal(matchesSchema(({ 'browser.open': 'browser-snapshot-result',
      'browser.snapshot': 'browser-snapshot-result', 'browser.extract': 'browser-extract-result',
      'browser.batch': 'browser-batch-result', 'browser.commit': 'browser-commit-result',
      'browser.keep': 'browser-empty' })[op], result), true);
    return envelope ? { kind: 'action.outcome', payload: { id: 'fixture-action',
      correlation_id: 'fixture-correlation', status: 'succeeded', result } } : structuredClone(result);
  };
  return { calls, transport };
}
