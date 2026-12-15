// Product-neutral observer contract. No world, provider, or fixed guest topology.
import { validateCacheUsage, prefixCacheDiagnostics } from '../prefix-cache/diagnostics.mjs';
export const SCHEMA = 'coglet-episode-scorecard/v1';
export const MILESTONES = ['input_to_hud_ms', 'submit_to_ack_ms',
  'submit_to_first_reply_ms', 'submit_to_first_action_ms'];
const array = value => Array.isArray(value) ? value : [];
const measured = value => typeof value === 'number' && Number.isFinite(value) && value >= 0;
export const timestamp = value => typeof value === 'number' ? value : Date.parse(value);
const quantile = (values, q) => values.length
  ? [...values].sort((a, b) => a - b)[Math.ceil(values.length * q) - 1] : null;
const summary = values => ({ samples: values.length, p50: quantile(values, .5), p95: quantile(values, .95) });

export function uniqueEvents(events) {
  const seen = new Set();
  return events.filter(event => {
    if (!event || typeof event.type !== 'string') throw Error('event requires a type');
    if (event.id == null) return true;
    const key = JSON.stringify([event.server_session ?? '', event.id]);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

export function evaluateEpisode(episode) {
  if (episode?.version !== 1 || !Array.isArray(episode.events)) throw Error('expected version 1 episode with events');
  const start = timestamp(episode.startedAt), end = timestamp(episode.endedAt);
  const durationMs = Number.isFinite(start) && Number.isFinite(end) && end >= start ? end - start : null;
  const defects = [], missing = [];
  const defect = (code, count = 1, evidence = null, category = 'reliability') => {
    if (count) defects.push({ code, category, severity: 'high', count, evidence });
  };
  // Untimed events belong to the supplied episode; timestamped history is clipped.
  const events = uniqueEvents(episode.events).filter(e => {
    const at = timestamp(e.time ?? e.at);
    return !Number.isFinite(at) || ((!Number.isFinite(start) || at >= start) && (!Number.isFinite(end) || at <= end));
  });
  if (durationMs === null) missing.push('wall-clock duration');
  const hops = events.filter(e => e.type === 'bus').map(e => e.data?.event ?? e.data ?? {});
  const rounds = events.filter(e => e.type === 'llm.complete').map(e => e.data ?? {})
    .concat(hops.filter(h => h.type === 'llm.complete'));
  const latencies = rounds.map(r => r.ms).filter(measured);
  if (!rounds.length || latencies.length !== rounds.length) missing.push('model latency');
  const counts = {
    totalErrors: events.filter(e => e.type === 'error').length,
    failedBusHops: hops.filter(h => h.ok === false).length,
    failedModelRounds: rounds.filter(r => r.ok === false).length,
    failedActions: events.filter(e => (e.type === 'trace.action' && e.data?.phase === 'result'
      || e.type === 'action.result') && (e.data?.ok === false || e.data?.receipt?.ok === false)).length,
    uncertainReceipts: events.filter(e => e.type === 'intent.report' && e.data?.status === 'uncertain').length,
  };
  for (const [code, count] of Object.entries(counts)) defect(code, count);
  const nodes = new Map(array(episode.initial?.coglets).map(c => [c.name, c]));
  for (const e of events) if (e.type === 'coglet.status') {
    if (!e.data?.name) throw Error('coglet.status requires name');
    nodes.set(e.data.name, e.data);
  }
  const healthy = c => c.health === 'healthy' || c.health === 'projected' && c.available === true;
  const expected = episode.expectedCoglets;
  if (expected !== undefined && (!Array.isArray(expected) || expected.some(n => typeof n !== 'string')))
    throw Error('expectedCoglets must be a list of names');
  const health = { total: nodes.size, healthy: [...nodes.values()].filter(healthy).length,
    unhealthy: [...nodes.values()].filter(c => !healthy(c)).map(c => c.name),
    absent: array(expected).filter(name => !nodes.has(name)),
    errors: [...nodes.values()].reduce((n, c) => n + (measured(c.errors) ? c.errors : 0), 0) };
  if (!nodes.size) missing.push('coglet health');
  defect('coglet-health', health.unhealthy.length + health.absent.length + (health.errors > 0 ? 1 : 0), health);

  // Upserts retain the latest value per turn; quantiles cover the last four turns.
  const turns = new Map(array(episode.initial?.latency).map(t => [t.id, t]));
  for (const e of events) if (e.type === 'turn.latency') {
    if (e.data?.id == null) throw Error('turn.latency requires id');
    turns.delete(e.data.id);
    turns.set(e.data.id, e.data);
  }
  const recent = [...turns.values()].slice(-4);
  const milestones = Object.fromEntries(MILESTONES.map(key => {
    const values = recent.map(t => t[key]).filter(measured);
    if (!recent.length || values.length !== recent.length) missing.push(`milestone:${key}`);
    return [key, summary(values)];
  }));
  validateCacheUsage(array(episode.usage));
  const usage = array(episode.usage).filter(u => {
    const at = timestamp(u.timestamp);
    return Number.isFinite(at) && (!Number.isFinite(start) || at >= start) && (!Number.isFinite(end) || at <= end);
  }).sort((a, b) => timestamp(a.timestamp) - timestamp(b.timestamp));
  const prompts = usage.map(u => u.prompt_tokens).filter(measured);
  if (!usage.length || prompts.length !== usage.length || usage.length !== rounds.length) missing.push('prompt token usage');
  const promptTokens = { samples: prompts.length, total: prompts.length ? prompts.reduce((a, b) => a + b, 0) : null,
    first: prompts[0] ?? null, last: prompts.at(-1) ?? null,
    growth: prompts.length ? prompts.at(-1) - prompts[0] : null,
    peak: prompts.length ? Math.max(...prompts) : null };
  // Products supply S8 audit results; the generic observer never infers DOM or memory parity.
  const ui = episode.ui ?? { checked: false };
  const checks = episode.parityChecks ?? ['uiParity', 'memoryParity'];
  if (!Array.isArray(checks) || !checks.length || checks.some(k => typeof k !== 'string')) throw Error('parityChecks must be nonempty');
  if (ui.checked !== true) missing.push('completed S8 audit');
  for (const key of checks) {
    if (ui[key] === false) defect(`ui-${key}`, 1, null, 'ui-memory-parity');
    else if (ui[key] !== true) missing.push(`S8:${key}`);
  }
  for (const violation of array(ui.violations)) defect('ui-check', 1, violation, 'ui-memory-parity');
  for (const error of array(episode.observerErrors)) defect('observer-error', 1, error, 'observation');
  return { version: 1, schema: SCHEMA, episode: { id: episode.id ?? null, runId: episode.runId ?? episode.id ?? null,
    milestone: episode.milestone ?? null }, mode: episode.mode ?? 'unknown',
    status: defects.length ? 'fail' : missing.length ? 'incomplete' : 'pass', passed: !defects.length && !missing.length,
    reliability: { ...counts, cogletHealth: health },
    efficiency: { durationMs, llmRounds: rounds.length, modelLatencyMs: summary(latencies),
      turnLatency: { window: 4, turns: recent.length, milestones }, promptTokens,
      prefixCache: prefixCacheDiagnostics(usage, timestamp) },
    uiMemoryParity: ui, coverage: { events: events.length, missing }, defects };
}

export function scorecardMarkdown(card) {
  const section = (title, data) => [`## ${title}`, ...Object.entries(data).map(([k, v]) => `- ${k}: ${JSON.stringify(v)}`), ''];
  return ['# Episode Scorecard', '', `Episode: ${card.episode.id ?? 'unnamed'}`, `Status: ${card.status}`, '',
    ...section('Reliability', card.reliability), ...section('Efficiency', card.efficiency),
    ...section('S8 UI & Memory Parity', card.uiMemoryParity), '## Defects',
    ...card.defects.map(d => `- ${d.code}: ${d.count}`), '', '## Missing Evidence',
    ...card.coverage.missing.map(m => `- ${m}`), ''].join('\n');
}
