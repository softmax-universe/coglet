// phrases: what's on my plate today | due today | overdue tasks
import { act, rows, unique, text } from '../_toolbox.mjs';
export default function* triageDailyPlate(obs, mem) {
  const overdue = yield act('asana_my_tasks', { due: 'overdue' });
  const today = yield act('asana_my_tasks', { due: 'today' });
  const replies = yield act('email.pending_replies');
  const change = obs.request.taskChange;
  if (change) {
    if (change.kind === 'create') {
      yield act('asana_create_task', change.fields);
    } else {
      const result = yield act('asana_search', { query: change.query });
      const task = unique(result);
      if (!task) return { status: 'needs_selection', spoken: 'Please name one specific task.' };
      yield act('asana_update_task', { id: task.id, ...change.fields });
    }
  }
  const tasks = [...new Map([...rows(overdue), ...rows(today)].map(t => [t.id, t])).values()];
  const repliesWaiting = replies.receipt.status !== 'completed';
  return { status: repliesWaiting ? 'partial' : 'completed', spoken: `${tasks.length} tasks overdue or due today: ${tasks.slice(0, 3).map(t => text(t.name)).join('; ') || 'none'}. ${repliesWaiting ? 'The pending-reply count is queued or unavailable.' : `${rows(replies).length} replies pending.`}` };
}
