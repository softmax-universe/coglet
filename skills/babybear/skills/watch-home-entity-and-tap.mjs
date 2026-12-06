// phrases: tap my wrist when | washer finishes | watch the front door | watch the garage
import { act, unique } from '../_toolbox.mjs';
export default function* watchHomeEntityAndTap(obs, mem) {
  const query = obs.request.entity ?? (/front door/i.test(obs.request.text) ? 'front door' : /garage/i.test(obs.request.text) ? 'garage' : 'washer');
  const entity = unique(yield act('ha.search', { query }));
  if (!entity) return { status: 'needs_selection', spoken: 'Please name one matching home entity.' };
  const then = obs.request.notification ?? { tool: 'watch.notify', args: { body: 'Your requested home transition occurred.' } };
  yield act('when', { entity: entity.id, to: obs.request.to ?? 'off', then });
  // Do not tap now: the adapter pairs the notification with the future transition.
  return { status: 'scheduled', spoken: 'The wrist notification is scheduled.' };
}
