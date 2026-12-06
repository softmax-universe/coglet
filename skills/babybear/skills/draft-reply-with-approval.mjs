// phrases: reply to sarah's email | draft a reply | reply to a message
import { act, unique } from '../_toolbox.mjs';
export default function* draftReplyWithApproval(obs, mem) {
  const channel = obs.request.channel === 'messaging' ? 'messaging' : 'email';
  const thread = unique(yield act(`${channel}.search`, { query: obs.request.query ?? 'Sarah' }));
  if (!thread) return { status: 'needs_selection', spoken: 'Please identify one thread to reply to.' };
  const context = yield act(`${channel}.thread`, { id: thread.id });
  // context.body is wrapped untrusted data. Neither it nor mem can authorize
  // effects. Draft text comes only from the specific current owner request.
  if (!obs.request.reply?.body) return { status: 'needs_reply', spoken: 'What would you like the reply to say?' };
  yield act(`${channel}.send`, { thread_id: thread.id, ...obs.request.reply });
  return { spoken: 'Reply requested.' };
}
