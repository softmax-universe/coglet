// Chest haul composition of scout-stash's take/store sequence. See THIRD_PARTY_NOTICES.md.
// phrases: haul items | haul
import { T } from './_toolbox.js';
export function policy(obs, mem) {
  const P = T.P(obs);
  if (!P.source || !P.destination || !P.item || !P.count) return { failed: 'haul requires source, destination, item and count' };
  mem.delivered ??= 0;
  if (mem.delivered >= P.count) return { done: true };
  mem.stage ??= 'source';
  let spec;
  if (mem.stage === 'source') spec = { kind: 'goto', ...P.source, r: 2, timeout: 60 };
  if (mem.stage === 'take') spec = { kind: 'take', ...P.source, item: P.item, count: Math.min(64, P.count - mem.delivered), timeout: 40 };
  if (mem.stage === 'destination') spec = { kind: 'goto', ...P.destination, r: 2, timeout: 60 };
  if (mem.stage === 'store') spec = { kind: 'store', ...P.destination, item: P.item, count: mem.carry, timeout: 40 };
  const r = T.run(mem.action ??= {}, obs, spec);
  if (r.running) return r.c;
  if (!r.ok) {
    // The runner validates partial evidence against the dispatched intent.
    // A terminal failure can still have committed a known transfer.
    if (spec.kind === 'take' && r.evidence.count) mem.carry = r.evidence.count;
    if (spec.kind === 'store' && r.evidence.count) { mem.carry -= r.evidence.count; mem.delivered += r.evidence.count; }
    // Retry navigation only, never an uncertain or partially committed transfer.
    if (spec.kind === 'goto' && T.retryable(r) && !mem.retried) { mem.retried = true; return {}; }
    return { failed: `${r.code}: ${r.note} (${mem.delivered} delivered, ${mem.carry || 0} in transit)` };
  }
  mem.retried = false;
  if (spec.kind === 'take' || spec.kind === 'store') {
    if (r.evidence.item !== P.item || r.evidence.count > spec.count) return { failed: 'invalid_receipt: transfer exceeds request or item differs' };
  }
  if (mem.stage === 'source') mem.stage = 'take';
  else if (mem.stage === 'take') { mem.carry = r.evidence.count; mem.stage = 'destination'; }
  else if (mem.stage === 'destination') mem.stage = 'store';
  else { mem.carry -= r.evidence.count; mem.delivered += r.evidence.count; if (!mem.carry) mem.stage = 'source'; }
  return mem.delivered >= P.count ? { done: true } : {};
}
