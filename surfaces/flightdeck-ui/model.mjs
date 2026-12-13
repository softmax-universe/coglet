// Product-neutral projections. No transport, authority, clock, or global browser state.
export const MEMORY_TABS = ['Timeline', 'World', 'Skills', 'Profile', 'Updates'];
export const LAYERS = ['L1', 'L2', 'L3', 'L4', 'L5'];
export const list = value => Array.isArray(value) ? value : [];
export const object = value => value && typeof value === 'object' && !Array.isArray(value) ? value : {};
export const label = value => value == null ? '—' : typeof value === 'object' ? JSON.stringify(value) : String(value);
export const ms = value => Number.isFinite(value) && value >= 0 ? `${Math.round(value)}ms` : '—';
export const health = item => ['healthy', 'running', 'ready', 'ok', 'connected', 'active', 'projected'].includes(
  String(item.health ?? item.status).toLowerCase()) ? 'healthy' : 'error';
export function taskStatus(task) {
  // A terminal phase or all-finished children do not prove a successful goal.
  const status = String(task.status ?? task.state ?? 'unknown').toLowerCase();
  if (/failed|refused|rejected|error|stuck|timeout|timed_out|deadline/.test(status)) return {text: status, tone: 'error'};
  return {text: status, tone: ['done', 'completed', 'succeeded', 'delivered'].includes(status) ? 'success' : 'neutral'};
}
export function busPayload(entry) {
  const envelope = object(entry.data);
  const event = object(envelope.event ?? entry.event);
  // Only unwrap known event envelopes; arbitrary payload objects stay intact.
  return event.params ?? event.payload ?? (Object.keys(event).length ? event : entry.payload ?? entry.data ?? entry);
}
export class HistoryRing {
  constructor(limit = 100) {
    if (!Number.isSafeInteger(limit) || limit < 1) throw new RangeError('Positive ring limit required');
    this.limit = limit; this.rows = [];
  }
  append(rows) {
    for (const row of list(rows)) {
      // Stable IDs allow SSE replay and partial-message replacement; id-less rows are distinct.
      const index = row.id == null ? -1 : this.rows.findIndex(old => old.id === row.id);
      if (index < 0) this.rows.push(structuredClone(row));
      else this.rows[index] = structuredClone(row);
      if (this.rows.length > this.limit) this.rows.shift();
    }
    return this.snapshot();
  }
  snapshot() { return structuredClone(this.rows); }
  clear() { this.rows = []; }
}
export function latencySummary(turns) {
  const rows = list(turns).slice(-100);
  const valid = key => rows.map(row => row[key]).filter(value => Number.isFinite(value) && value >= 0);
  const ack = valid('submit_to_ack_ms'), reply = valid('submit_to_first_reply_ms');
  const sorted = reply.slice().sort((a, b) => a - b);
  const percentile = p => sorted.length ? sorted[Math.max(0, Math.ceil(sorted.length * p) - 1)] : null;
  return {ack: ack.at(-1) ?? null, reply: reply.at(-1) ?? null, p50: percentile(.5), p95: percentile(.95), count: reply.length};
}
export function memoryRows(memory, tab) {
  const value = memory?.[tab.toLowerCase()];
  if (Array.isArray(value)) return value.map((row, i) => ({key: row.id ?? row.name ?? i, title: row.title ?? row.name ?? row.id ?? row.summary ?? row.text ?? `Entry ${i + 1}`, value: row}));
  if (!value || value.available === false) return null;
  return Object.entries(value).filter(([key]) => key !== 'available').flatMap(([group, entries]) =>
    list(entries).map((row, i) => ({key: `${group}:${row.id ?? row.name ?? i}`, group,
      title: typeof row === 'string' ? row : row.title ?? row.name ?? row.id ?? row.summary ?? row.text ?? `Entry ${i + 1}`, value: row})));
}
