// Data-only helpers. No transport, credentials, authority, or ambient clock.
export const act = (tool, args = {}) => ({ tool, args });
export const rows = result => Array.isArray(result?.items) ? result.items : [];
export const untrusted = (value, source) => Object.freeze({
  trust: 'untrusted', source, value,
});
export function text(value) {
  // Wrappers deliberately do not coerce back into executable instructions.
  return typeof value === 'string' ? value.replace(/[\r\n\t]+/g, ' ').slice(0, 180) : '';
}
export function unique(result) {
  const items = rows(result);
  return items.length === 1 ? items[0] : null;
}
export function assetQuery(request, today) {
  const q = { query: request.query ?? 'whiteboard', person: request.person ?? 'me',
    kind: request.kind ?? 'image', limit: 10 };
  if (request.from) q.from = request.from;
  if (request.to) q.to = request.to;
  // Host supplies the owner's local calendar date; never use the worker timezone.
  if (!q.from && /thursday/i.test(request.text ?? '') && /^\d{4}-\d{2}-\d{2}$/.test(today ?? '')) {
    const day = new Date(`${today}T12:00:00Z`);
    day.setUTCDate(day.getUTCDate() - ((day.getUTCDay() + 3) % 7));
    q.from = q.to = day.toISOString().slice(0, 10);
  }
  return q;
}
