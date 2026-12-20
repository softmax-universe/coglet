// Migration adapter for CraftMax's existing read-only sidecar projection.
// Keep runtime/transport, selection authority, and Minecraft data producers in CraftMax.
import {list, object} from './model.mjs';
export function fromCraftMax(overview, {scope, slow, messages, events, latency} = {}) {
  if (typeof scope !== 'string' || !scope) throw new TypeError('An owner/helper/session scope is required');
  const native = object(overview.native), memory = object(overview.memory);
  const fast = object(native.fast_loop?.concierge), tasks = list(overview.tasks);
  const goal = native.slow_loop?.active_goal;
  const recent = events ?? overview.recent_events;
  const edges = list(recent).flatMap(entry => {
    const data = object(entry.data), event = object(data.event);
    const from = data.publisher ?? event.source ?? event.from, to = event.to ?? event.target;
    return from != null && to != null ? [{from, to}] : [];
  });
  return {
    scope, coglets: list(overview.coglets), edges, events: list(recent),
    memory: {...memory,
      timeline: Array.isArray(memory.timeline) ? memory.timeline : memory.timeline?.entries,
      updates: memory['memory/updates'] ?? memory.updates},
    slow: slow ?? native.slow_loop?.prompt_xray,
    // Older sidecars only expose a flat concierge prompt: do not invent L1-L5 contents.
    fast: fast.prompt_xray ?? {layers: [{id: 'L1', title: 'Concierge input', available: fast.prompt != null, content: fast.prompt}]},
    work: [...(goal ? [{id: 'active-goal', ...goal}] : []), ...tasks.filter(task => task.loop?.worker !== 'factory')],
    factory: native.factory?.tasks ?? tasks.filter(task => task.loop?.worker === 'factory'),
    messages: messages ?? overview.chat, latency: latency ?? overview.latency,
  };
}
