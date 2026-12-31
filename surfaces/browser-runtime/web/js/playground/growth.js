// Owner-only Growth & changes view rendered from GET /v1/connect/growth.
// Pure DOM construction via createElement + textContent (no innerHTML).

const AXES = new Set(["reliability", "latency", "simplification", "meta"]);
const STATUSES = new Set(["applied", "verified", "rolled_back", "scheduled", "observed"]);
const STATUS_LABELS = {
  applied: "applied",
  verified: "verified",
  rolled_back: "rolled back",
  scheduled: "scheduled",
  observed: "observed",
};

/** Normalize raw API payload (array or `{ entries: [...] }`) into newest-first GrowthEntry items. */
export function parseGrowthEntries(raw) {
  const list = Array.isArray(raw) ? raw : Array.isArray(raw?.entries) ? raw.entries : [];
  const parsed = [];
  for (const item of list) {
    if (!item || typeof item !== "object") continue;
    const summary = typeof item.summary === "string" ? item.summary.trim() : "";
    if (!summary) continue;
    const ts = Number(item.ts_ms);
    const rawAxis = item.axis === "success" ? "reliability" : item.axis;
    const axis = AXES.has(rawAxis) ? rawAxis : "meta";
    const status = STATUSES.has(item.status) ? item.status : "observed";
    const target = typeof item.target === "string" ? item.target.trim() : "";
    const metrics = item.metrics && typeof item.metrics === "object" ? item.metrics : undefined;
    parsed.push({
      ts_ms: Number.isFinite(ts) && ts > 0 ? ts : 0,
      axis,
      status,
      target,
      summary,
      metrics,
    });
  }
  parsed.sort((a, b) => b.ts_ms - a.ts_ms);
  return parsed;
}

function finiteNumber(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

/** Summarize newest-first growth entries into headline metrics and status counts. */
export function summarizeGrowth(entries) {
  let applied = 0;
  let verified = 0;
  let rolledBack = 0;
  let scheduled = 0;
  const successSamples = [];
  const p50Samples = [];

  for (const entry of entries) {
    if (entry.status === "applied") applied += 1;
    else if (entry.status === "verified") verified += 1;
    else if (entry.status === "rolled_back") rolledBack += 1;
    else if (entry.status === "scheduled") scheduled += 1;

    const success = finiteNumber(entry.metrics?.success_pct);
    if (success !== undefined) successSamples.push(success);
    const p50 = finiteNumber(entry.metrics?.p50_ms);
    if (p50 !== undefined) p50Samples.push(p50);
  }

  const latestSuccessPct = successSamples[0];
  const successDeltaPct = successSamples.length >= 2
    ? latestSuccessPct - successSamples[successSamples.length - 1]
    : undefined;
  const latestP50Ms = p50Samples[0];
  const p50DeltaMs = p50Samples.length >= 2
    ? latestP50Ms - p50Samples[p50Samples.length - 1]
    : undefined;

  return {
    total: entries.length,
    applied,
    verified,
    rolledBack,
    scheduled,
    latestSuccessPct,
    successDeltaPct,
    latestP50Ms,
    p50DeltaMs,
  };
}

function formatMs(ms) {
  if (ms === undefined) return "—";
  if (Math.abs(ms) >= 1000) return `${(ms / 1000).toFixed(1)}s`;
  return `${Math.round(ms)}ms`;
}

function formatDelta(value, suffix, lowerIsBetter = false) {
  if (value === undefined || Math.abs(value) < 0.05) return "";
  const sign = value > 0 ? "+" : "";
  const formatted = suffix === "ms"
    ? `${sign}${formatMs(value)}`
    : `${sign}${Math.round(value)}${suffix}`;
  const good = lowerIsBetter ? value < 0 : value > 0;
  return { text: formatted, tone: good ? "good" : "warn" };
}

function formatTimestamp(tsMs) {
  if (!tsMs) return "";
  const date = new Date(tsMs);
  if (Number.isNaN(date.getTime())) return "";
  return date.toISOString().slice(0, 16).replace("T", " ") + " UTC";
}

function el(doc, tag, className, text) {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

/** Render summary pills and newest-first timeline (max 20 entries) into container. */
export function renderGrowth(container, entries, doc = globalThis.document) {
  const summary = summarizeGrowth(entries);
  const metrics = el(doc, "div", "growth-metrics");

  const makeCard = (label, value, delta, note) => {
    const card = el(doc, "div", "growth-card");
    card.append(el(doc, "span", "growth-label", label));
    const row = el(doc, "div", "growth-value-row");
    row.append(el(doc, "strong", "growth-value", value));
    if (delta) row.append(el(doc, "span", `growth-delta ${delta.tone}`, delta.text));
    card.append(row);
    if (note) card.append(el(doc, "span", "growth-note", note));
    return card;
  };

  metrics.append(
    makeCard(
      "Success",
      summary.latestSuccessPct === undefined ? "—" : `${Math.round(summary.latestSuccessPct)}%`,
      formatDelta(summary.successDeltaPct, "%", false),
    ),
    makeCard(
      "Median latency",
      formatMs(summary.latestP50Ms),
      formatDelta(summary.p50DeltaMs, "ms", true),
    ),
    makeCard(
      "Changes",
      String(summary.applied + summary.verified),
      undefined,
      [
        summary.scheduled ? `${summary.scheduled} scheduled` : "",
        summary.rolledBack ? `${summary.rolledBack} rolled back` : "",
      ].filter(Boolean).join(" · "),
    ),
  );

  const list = el(doc, "ol", "growth-timeline");
  for (const entry of entries.slice(0, 20)) {
    const item = el(doc, "li", "growth-item");
    const meta = el(doc, "div", "growth-meta");
    meta.append(el(doc, "span", `growth-badge axis-${entry.axis}`, entry.axis));
    meta.append(el(doc, "span", `growth-badge status-${entry.status}`, STATUS_LABELS[entry.status] ?? entry.status));
    if (entry.target) meta.append(el(doc, "span", "growth-target", entry.target));
    const ts = formatTimestamp(entry.ts_ms);
    if (ts) meta.append(el(doc, "time", "growth-time", ts));
    item.append(meta);
    item.append(el(doc, "p", "growth-summary", entry.summary));
    list.append(item);
  }

  container.replaceChildren(metrics, list);
  return summary;
}
