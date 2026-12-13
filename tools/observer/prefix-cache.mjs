// Optional, descriptive diagnostics for normalized usage. Never infer provider hits.
export const MAX_USAGE_ROWS = 100000;
const own = (row, key) => Object.hasOwn(row, key);
const labels = ['call_id', 'route', 'provider', 'coglet'];
const digests = ['prefix_digest', 'kit_digest'];
const tokenCount = n => Number.isSafeInteger(n) && n >= 0;
const sum = (a, b) => {
  const value = a + b;
  if (!Number.isSafeInteger(value)) throw Error('cache diagnostics token total exceeds safe integer');
  return value;
};

export function validateCacheUsage(rows) {
  if (rows.length > MAX_USAGE_ROWS) throw Error('usage exceeds 100000 row budget');
  const calls = new Set();
  for (const row of rows) {
    if (!row || typeof row !== 'object' || Array.isArray(row)) throw Error('usage requires object rows');
    for (const key of labels) if (own(row, key) &&
      (typeof row[key] !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._:/@+-]{0,127}$/.test(row[key])))
      throw Error(`usage ${key} must be a 1..128 character opaque identifier`);
    for (const key of digests) if (own(row, key) &&
      (typeof row[key] !== 'string' || !/^[a-f0-9]{64}$/.test(row[key])))
      throw Error(`usage ${key} must be a lowercase SHA-256 hex digest`);
    if (own(row, 'cached_tokens') && (!tokenCount(row.cached_tokens) ||
      !tokenCount(row.prompt_tokens) || row.cached_tokens > row.prompt_tokens))
      throw Error('usage cached_tokens requires safe integer counts, 0 <= cached_tokens <= prompt_tokens');
    if (own(row, 'call_id')) {
      const key = JSON.stringify([row.provider ?? null, row.route ?? null, row.call_id]);
      if (calls.has(key)) throw Error('duplicate usage call_id within provider/route');
      calls.add(key);
    }
  }
}

// Input is already clipped and timestamp-sorted. Tied timestamps are ambiguous,
// not consecutive. Missing digests break the chain rather than bridging a gap.
export function prefixCacheDiagnostics(rows, timestamp) {
  const routes = new Map(), coglets = new Map(), times = new Map();
  const scope = row => JSON.stringify([row.provider ?? null, row.route, row.coglet]);
  for (const row of rows) if (row.route && row.coglet) {
    const key = JSON.stringify([scope(row), timestamp(row.timestamp)]);
    times.set(key, (times.get(key) ?? 0) + 1);
  }
  const unambiguous = row => times.get(JSON.stringify([scope(row), timestamp(row.timestamp)])) === 1;
  for (const row of rows) {
    const provider = row.provider ?? null, route = row.route ?? null;
    const routeKey = JSON.stringify([provider, route]);
    if (!routes.has(routeKey)) routes.set(routeKey, { provider, route, calls: 0,
      promptSamples: 0, promptTokens: null, promptTotalExact: true, measuredCalls: 0,
      measuredPromptTokens: null, cachedTokens: null, tokenCoverage: null, measurementCoverage: null });
    const r = routes.get(routeKey);
    r.calls++;
    if (tokenCount(row.prompt_tokens)) {
      r.promptSamples++;
      // Legacy prompt usage must not become invalid because an optional total
      // cannot be represented exactly. Keep its sample count, but mark unknown.
      if (r.promptTotalExact) {
        const total = (r.promptTokens ?? 0) + row.prompt_tokens;
        r.promptTotalExact = Number.isSafeInteger(total);
        r.promptTokens = r.promptTotalExact ? total : null;
      }
    }
    if (own(row, 'cached_tokens')) {
      r.measuredCalls++;
      r.measuredPromptTokens = sum(r.measuredPromptTokens ?? 0, row.prompt_tokens);
      r.cachedTokens = sum(r.cachedTokens ?? 0, row.cached_tokens);
    }
    // Unknown route/coglet cannot establish consecutive-call custody.
    if (!row.coglet || !row.route) continue;
    const key = JSON.stringify([provider, route, row.coglet]);
    if (!coglets.has(key)) coglets.set(key, { provider, route, coglet: row.coglet,
      calls: 0, prefix: { comparisons: 0, changes: 0 }, kit: { comparisons: 0, changes: 0 }, previous: null });
    const c = coglets.get(key), previous = c.previous;
    c.calls++;
    for (const [field, name] of [['prefix_digest', 'prefix'], ['kit_digest', 'kit']]) {
      if (previous && unambiguous(previous) && unambiguous(row) &&
        timestamp(previous.timestamp) < timestamp(row.timestamp) && previous[field] && row[field]) {
        c[name].comparisons++;
        if (previous[field] !== row[field]) c[name].changes++;
      }
    }
    c.previous = row;
  }
  for (const r of routes.values()) {
    r.tokenCoverage = r.measuredPromptTokens > 0 ? r.cachedTokens / r.measuredPromptTokens : null;
    r.measurementCoverage = r.measuredCalls / r.calls;
  }
  return { routes: [...routes.values()], coglets: [...coglets.values()].map(({ previous, ...c }) => c) };
}
