// phrases: how did i sleep | check my health | sleep and recovery
import { act, text } from '../_toolbox.mjs';
export default function* checkHealthAndSleep(obs, mem) {
  const end = obs.nowSeconds;
  const days = obs.request.days ?? 1;
  if (!Number.isFinite(days) || days <= 0) return { status: 'invalid_window', spoken: 'Please choose a positive health window.' };
  const health = yield act('ios.health.read', { type: obs.request.metric ?? 'restingHeartRate',
    start: Math.max(0, end - Math.ceil(Math.min(days, 31) * 86400)), end });
  const sleep = yield act('eight_sleep.snapshot');
  const waiting = ['scheduled', 'queued', 'unknown'].includes(health.receipt.status);
  const sleepWaiting = sleep.receipt.status !== 'completed';
  return { status: waiting || sleepWaiting ? 'partial' : 'completed', spoken: `${waiting ? 'The watch reading is queued or unavailable; open Baby Bear on your watch. ' : `Watch: ${text(health.summary)}. `}Sleep and recovery: ${sleepWaiting ? 'queued or unconfirmed' : text(sleep.summary) || 'not available yet'}.` };
}
