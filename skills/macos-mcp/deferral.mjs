import { CatalogBudget, digest, wire } from './_toolbox.mjs';

// Usage-driven schema deferral (#659, tool-deferral slice only). Presentation
// only: it never grants, widens or removes a capability, never consults a
// clock, model or tokenizer, and never mutates its inputs or recorded history.
// Stubs are names-only; a schema is (re)materialized solely from the current
// granted catalog entry whose pinned schema_sha256 matches the schema bytes.

const MAX_EVENTS = 65536;
const MAX_WINDOW = 2 ** 31;
const text = (v, max) => typeof v === 'string' && v.length >= 1 && v.length <= max;
const keyOf = (server, tool) => JSON.stringify([server, tool]);
const fail = code => { throw new Error(code); };
const byteLength = value => Buffer.byteLength(value, 'utf8');
export const TOKENS_UNKNOWN = 'unknown_no_exact_tokenizer';

function config(options) {
  const { window, mode = 'observe', now, historyLimit = 4096 } = options ?? {};
  if (!Number.isSafeInteger(window) || window < 1 || window > MAX_WINDOW
      || !['observe', 'enforce'].includes(mode)
      || !(now === undefined || (Number.isSafeInteger(now) && now >= 0))
      || !Number.isSafeInteger(historyLimit) || historyLimit < 0 || historyLimit > MAX_EVENTS) {
    fail('invalid_deferral_config');
  }
  return { window, mode, now, historyLimit };
}

/** Deterministic, bounded usage derivation. `history` is a complete cursor chain
 * of pages `{ cursor?, events: [{ server, tool, seq }], next_cursor? }`.
 * Duplicate events collapse; malformed events are counted and skipped, never
 * guessed at. A truncated, looping or over-limit chain refuses: missing history
 * would make used tools look unused. */
export function deriveUsage(history, { historyLimit = 4096, now } = {}) {
  if (!Array.isArray(history)) fail('invalid_history');
  const seen = new Set(), cursors = new Set(), accepted = [];
  let events = 0, duplicates = 0, malformed = 0, expected;
  for (const page of history) {
    if (!page || typeof page !== 'object' || !Array.isArray(page.events)
        || !(page.cursor === undefined || text(page.cursor, 512))
        || !(page.next_cursor === undefined || text(page.next_cursor, 512))) fail('history_cursor_invalid');
    if (page.cursor !== expected) fail('history_cursor_mismatch');
    events += page.events.length + 1; // empty pages cost one unit: no free paging loops
    if (events > historyLimit) fail('history_limit');
    for (const event of page.events) {
      const ok = event && typeof event === 'object' && !Array.isArray(event)
        && Object.keys(event).length === 3 && text(event.server, 64) && text(event.tool, 128)
        && Number.isSafeInteger(event.seq) && event.seq >= 0 && (now === undefined || event.seq <= now);
      if (!ok) { malformed++; continue; }
      const id = JSON.stringify([event.server, event.tool, event.seq]);
      if (seen.has(id)) { duplicates++; continue; }
      seen.add(id);
      accepted.push({ server: event.server, tool: event.tool, seq: event.seq });
    }
    expected = page.next_cursor;
    if (expected !== undefined) {
      if (cursors.has(expected)) fail('history_cursor_loop');
      cursors.add(expected);
    }
  }
  if (expected !== undefined) fail('history_incomplete');
  const latest = accepted.reduce((m, e) => Math.max(m, e.seq), 0);
  return { events: accepted, latest, stats: { accepted: accepted.length, duplicates, malformed, pages: history.length } };
}

function grantedCatalog(catalog) {
  if (!catalog || !Array.isArray(catalog.tools)) fail('invalid_catalog');
  const byKey = new Map();
  for (const tool of catalog.tools) {
    if (!wire('mcp-tool-info', tool)) fail('invalid_catalog');
    const key = keyOf(tool.server, tool.tool);
    if (byKey.has(key)) fail('duplicate_tool');
    byKey.set(key, tool);
  }
  return byKey;
}
function schemaIndex(schemas) {
  const index = new Map();
  if (!Array.isArray(schemas)) return index;
  for (const s of schemas) {
    if (!s || typeof s.server !== 'string' || typeof s.tool !== 'string' || typeof s.schema_json !== 'string') continue;
    const key = keyOf(s.server, s.tool);
    index.set(key, [...(index.get(key) ?? []), s.schema_json]);
  }
  return index;
}
const refusal = reason => ({ ok: false, reason });

// Verify against the pin, charging the schema text before digesting/copying it.
function verified(tool, candidates, budget) {
  if (candidates?.length !== 1) return refusal(candidates ? 'schema_ambiguous' : 'schema_missing');
  try { budget.reserve(candidates[0]); }
  catch (e) { if (e?.message === 'resource_exhausted') return refusal('resource_exhausted'); throw e; }
  if (digest(candidates[0]) !== tool.schema_sha256) return refusal('schema_pin_mismatch');
  return { ok: true, entry: { server: tool.server, tool: tool.tool, effect: tool.effect,
    approval: tool.approval, accounts: [...tool.accounts], schema_sha256: tool.schema_sha256,
    schema_json: candidates[0] } };
}
const stubOf = tool => ({ server: tool.server, tool: tool.tool, deferred: true });
const serialize = (revision, entries) => JSON.stringify({ revision: String(revision), tools: entries });

/** Project the granted catalog. `observe` (default) reports what would be saved
 * and presents every verified schema; `enforce` presents stubs for tools with
 * zero use in the window. Tool order is the catalog order, so unchanged tools
 * keep their bytes. Unverifiable schemas are never presented (stub + reason). */
export function project({ catalog, schemas = [], history = [], deferral, budget, catalogLimits } = {}) {
  const cfg = config(deferral);
  const granted = grantedCatalog(catalog);
  const charge = budget ?? new CatalogBudget(catalogLimits);
  charge.reserve(history);
  const usage = deriveUsage(history, { historyLimit: cfg.historyLimit, now: cfg.now });
  const now = cfg.now ?? usage.latest;
  const windowElapsed = now >= cfg.window;
  const used = new Set(usage.events.filter(e => e.seq > now - cfg.window).map(e => keyOf(e.server, e.tool)));
  const index = schemaIndex(schemas);

  const full = [], shown = [], deferred = [], unverified = [];
  for (const [key, tool] of granted) {
    const check = verified(tool, index.get(key), charge);
    if (!check.ok) {
      if (check.reason === 'resource_exhausted') fail('resource_exhausted');
      unverified.push({ server: tool.server, tool: tool.tool, reason: check.reason });
      full.push(stubOf(tool)); shown.push(stubOf(tool));
      continue;
    }
    full.push(check.entry);
    if (cfg.mode === 'enforce' && windowElapsed && !used.has(key)) {
      const stub = stubOf(tool);
      deferred.push({ server: tool.server, tool: tool.tool,
        bytes_saved: byteLength(JSON.stringify(check.entry)) - byteLength(JSON.stringify(stub)) });
      shown.push(stub);
    } else shown.push(check.entry);
  }
  const candidates = [];
  if (cfg.mode === 'observe' && windowElapsed) {
    for (const entry of full) {
      if (!('schema_json' in entry) || used.has(keyOf(entry.server, entry.tool))) continue;
      candidates.push({ server: entry.server, tool: entry.tool,
        bytes_saved: byteLength(JSON.stringify(entry)) - byteLength(JSON.stringify(stubOf(entry))) });
    }
  }
  const baseline = serialize(catalog.revision, full), serialized = serialize(catalog.revision, shown);
  const baselineBytes = byteLength(baseline), projectedBytes = byteLength(serialized);
  const wouldSave = (cfg.mode === 'enforce' ? deferred : candidates).reduce((n, d) => n + d.bytes_saved, 0);
  return {
    serialized,
    report: {
      mode: cfg.mode, window: cfg.window, now, window_elapsed: windowElapsed,
      history: usage.stats,
      tools: { total: granted.size, presented: shown.filter(e => 'schema_json' in e).length,
        deferred: deferred.length, unverified: unverified.length },
      deferred, would_defer: candidates, unverified,
      savings: {
        unit: 'utf8_bytes', baseline_bytes: baselineBytes, projected_bytes: projectedBytes,
        bytes_saved: baselineBytes - projectedBytes, candidate_bytes_saved: wouldSave,
        tokens_saved: null, tokens: TOKENS_UNKNOWN,
      },
    },
  };
}

/** Materialize one tool's schema on demand from the CURRENT granted catalog.
 * Absent (revoked/unknown), ungranted (no accounts), ambiguous, unpinned or
 * mismatched tools refuse. A stub, projection or history is never authority. */
export function expand({ catalog, schemas = [], server, tool, revision, budget, catalogLimits } = {}) {
  if (!text(server, 64) || !text(tool, 128)) return refusal('invalid_request');
  if (!catalog || !Array.isArray(catalog.tools)) return refusal('invalid_catalog');
  if (revision !== undefined && revision !== catalog.revision) return refusal('catalog_changed');
  const matches = catalog.tools.filter(t => t?.server === server && t?.tool === tool);
  if (matches.length === 0) return refusal('unknown_tool');
  if (matches.length > 1) return refusal('duplicate_tool');
  if (!wire('mcp-tool-info', matches[0])) return refusal('invalid_catalog');
  if (matches[0].accounts.length === 0) return refusal('not_granted');
  const charge = budget ?? new CatalogBudget(catalogLimits);
  return verified(matches[0], schemaIndex(schemas).get(keyOf(server, tool)), charge);
}
