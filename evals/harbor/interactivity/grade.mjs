// Harbor boundary: fail closed, normalize scores, retain raw evidence separately.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const keys = {
  'turn-latency-and-ack': ['ack_p95_score', 'first_reply_p95_score'],
  'barge-in-heard-honesty': ['heard_only_score', 'stop_fence_score'],
  'async-background-survival': ['immediate_replies_score', 'mission_survival_score', 'completion_injection_score'],
};
export function grade(task, probe) {
  if (!keys[task]) throw new Error('unknown task');
  const scores = probe?.subRewards;
  if (!scores || Object.keys(scores).sort().join() !== [...keys[task]].sort().join()) {
    throw new Error('missing or unexpected subRewards');
  }
  for (const value of Object.values(scores)) {
    if (typeof value !== 'number' || !Number.isFinite(value) || value < 0 || value > 1) {
      throw new Error('subRewards must be finite numbers in [0, 1]');
    }
  }
  if (!probe.evidence || typeof probe.evidence !== 'object') throw new Error('missing evidence');
  return { reward: Math.min(...Object.values(scores)), subRewards: scores,
    reason: task === 'turn-latency-and-ack'
      ? `Offline Face: raw ms ${JSON.stringify(probe.evidence.snapshot?.rolling)}; budgets ack=250ms, reply=1000ms`
      : 'Scripted offline production-mechanism probe; see evidence.json (not live/native qualification).' };
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [task, input] = process.argv.slice(2);
  const output = process.env.HARBOR_VERIFIER_LOG_DIR;
  if (!output) throw new Error('HARBOR_VERIFIER_LOG_DIR required');
  try {
    const probe = JSON.parse(readFileSync(input, 'utf8'));
    const reward = grade(task, probe);
    writeFileSync(join(output, 'evidence.json'), `${JSON.stringify(probe.evidence, null, 2)}\n`);
    writeFileSync(join(output, 'reward.json'), `${JSON.stringify(reward)}\n`);
  } catch (error) {
    // A build/probe/schema failure is never a cached success or an invented zero
    // latency. The log supplies the diagnostic; the task fails deterministically.
    writeFileSync(join(output, 'reward.json'), `${JSON.stringify({reward: 0,
      reason: `Probe failed: ${error.message}`, subRewards: Object.fromEntries((keys[task] ?? []).map(k => [k, 0]))})}\n`);
    process.exitCode = 1;
  }
}
