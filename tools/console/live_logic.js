// Pure live-follow logic for app.js. No DOM, network or timers: everything
// takes its clock / state explicitly so it can be pinned with `node --test`.
export const ACTIVITY_MS = 1800;
export const MAX_SEEN_EVENTS = 2048;
export const LOG_WINDOW = 2048;

// Presence state -> badge text drawn above a node. Absent has no badge.
export const PRESENCE_LABELS = Object.freeze({
  present: 'PRESENT',
  attention: 'ATTENTION',
  aggregate: 'PRESENT \u00b7 DESCENDANTS',
  unknown: '? PRESENCE UNKNOWN',
});
export const presenceLabel = p => Object.hasOwn(PRESENCE_LABELS, p) ? PRESENCE_LABELS[p] : undefined;

export const eventKey = e => JSON.stringify([e.source, e.target, e.seq, e.correlation_id]);
export const edgeKey = (source, target) => source + '|' + target;

// Record newly seen events: marks activity[source|target]=now for each unseen
// event, then evicts the oldest seen keys beyond `max` (insertion order).
export function recordEvents(events, seen, activity, now, max = MAX_SEEN_EVENTS) {
  for (const e of events) {
    const key = eventKey(e);
    if (!seen.has(key)) { seen.add(key); activity.set(edgeKey(e.source, e.target), now); }
  }
  while (seen.size > max) seen.delete(seen.values().next().value);
}

// Drop activity entries older than the decay window.
export function decayActivity(activity, now, windowMs = ACTIVITY_MS) {
  for (const [key, at] of activity) if (now - at > windowMs) activity.delete(key);
}

export function edgeFlow(activity, source, target, now, windowMs = ACTIVITY_MS) {
  return now - (activity.get(edgeKey(source, target)) ?? -Infinity) < windowMs ? 'active' : 'idle';
}

// One poll tick: record, decay, then stamp every edge with its flow.
export function applyActivity(edges, events, seen, activity, now) {
  recordEvents(events, seen, activity, now);
  decayActivity(activity, now);
  for (const e of edges) e.flow = edgeFlow(activity, e.source, e.target, now);
}

// Hex string -> bytes. Pairs are decoded left to right; a trailing odd nibble
// is ignored and non-hex pairs become 0 (NaN coerced by Uint8Array).
export const hexToBytes = hex => Uint8Array.from(hex.match(/../g) ?? [], b => parseInt(b, 16));

// Append decoded tail bytes to the previous text and keep the last `max` chars.
export function appendTail(previousText, hex, max = LOG_WINDOW, decoder) {
  return ((previousText ?? '') + (decoder ?? new TextDecoder()).decode(hexToBytes(hex), {stream: !!decoder})).slice(-max);
}

// One captured target in one producer session owns its decoder. UTF-8 streaming
// retains at most three incomplete trailing bytes, even after an empty read.
// Keep it on the same record as text/cursor so every lifecycle deletion resets
// all three together. A read reaching today's EOF is not the end of the stream.
export function appendCapturedTail(previous, hex, offset, max = LOG_WINDOW) {
  const decoder = previous?.decoder ?? new TextDecoder();
  return {text: appendTail(previous?.text, hex, max, decoder), offset, decoder};
}
