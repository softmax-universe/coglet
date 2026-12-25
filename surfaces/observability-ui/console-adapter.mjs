/**
 * Read-only adapter: router `console.json` (version 1) -> ObservabilitySnapshot.
 *
 * Pure and synchronous: no fetch, sockets, timers, DOM or credentials. The host
 * owns transport/auth and passes the parsed export plus its own receipt time.
 * Missing numeric fields stay `null` (rendered as an explicit empty state);
 * nothing is fabricated, and a stale/error/foreign export throws so the host
 * clears the view instead of showing old data as live.
 *
 * Export fields consumed (see tools/console/LIVE.md):
 *   hub, session, published_at, presence?, process? { cpu_pct, rss_bytes },
 *   targets[] { coglet, device, connected, status?, events[], turn_latency?,
 *               usage? { tokens_per_min } }
 */

export const MAX_EXPORT_AGE_SEC = 8;
const ID64 = /^[0-9a-f]{64}$/;
const COGLET = /^coglet:[0-9a-f]{64}$/;
const MAX_TARGETS = 16;

const num = v => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : null);
// Hub-id and coglet-id share the 64-hex tail; a coglet id carries a `coglet:` prefix.
const short = id => id.replace(/^[a-z]+:/, '').slice(0, 8);

export function fmtBytes(v) {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—';
  if (v >= 1024 ** 3) return `${(v / 1024 ** 3).toFixed(1)} GiB`;
  if (v >= 1024 ** 2) return `${(v / 1024 ** 2).toFixed(1)} MiB`;
  if (v >= 1024) return `${(v / 1024).toFixed(1)} KiB`;
  return `${Math.round(v)} B`;
}
export function fmtPct(v) {
  return v === null || v === undefined || !Number.isFinite(v) ? '—' : `${v.toFixed(1)}%`;
}

function lifecycle(status) {
  const state = status && typeof status === 'object' ? status.state : null;
  if (state === 'running') return 'healthy';
  if (state === 'paused') return 'attention';
  if (state === 'faulted') return 'degraded';
  if (state === 'stopped') return 'stopped';
  return 'unknown'; // missing/stale health is unknown, never stopped
}

function point(label, v) { return { t: label, v }; }
/** A single honest live sample per window; history is not invented. */
function singleSample(key, label, shortLabel, unit, color, v) {
  if (v === null) return { key, label, shortLabel, unit, color, windows: {} };
  const w = [point('now', v)];
  return { key, label, shortLabel, unit, color, windows: { '5m': w, '1h': w, '6h': w, '24h': w } };
}

// Percentiles over the router's last retained turns, not over a time range, so the labels say so. No sample, no
// metric. `latency` in the key makes a multi-selection take the max of each percentile instead of the sum.
function latencyMetrics(turnLatency) {
  const r = turnLatency?.rolling?.submit_to_first_reply_ms;
  if (!(num(r?.count) > 0)) return [];
  const cap = num(turnLatency.capacity);
  const span = cap > 0 ? `last ≤${cap} turns` : 'recent turns';
  return [['p50', '#82dfb0'], ['p95', '#ef8fb0']].flatMap(([p, color]) => {
    const v = num(r[p]);
    return v === null ? [] : [singleSample(
      `first_reply_latency_${p}_ms`, `Submit to first reply ${p} (${span}, any time range)`,
      `Reply ${p} · last turns`, 'ms', color, v)];
  });
}

function targetNode(t, at) {
  const tokens = num(t.usage?.tokens_per_min);
  const st = t.status && typeof t.status === 'object' ? t.status : null;
  // `step` is not mapped to `stats.steps`: the runtime also advances it for aborted steps.
  const waiting = num(st?.pending);
  const events = (Array.isArray(t.events) ? t.events : []).slice(0, 64).map((e, i) => ({
    ts: '', ageMin: 0,
    kind: 'signal',
    type: typeof e?.kind === 'string' ? e.kind.slice(0, 128) : 'event',
    source: typeof e?.source === 'string' ? e.source : '',
    summary: `Observed delivery #${typeof e?.seq === 'string' ? e.seq : i}`,
    payload: '', // payloads are never exported by the router
  }));
  return {
    id: t.coglet,
    segment: `Coglet${short(t.coglet)}`,
    label: short(t.coglet),
    kind: 'coglet',
    status: lifecycle(st),
    subtitle: `${t.connected ? 'connected' : 'disconnected'} · ${tokens === null ? '— tok/m' : `${tokens} tok/m`}`,
    description: st ? `step ${st.step ?? '—'} · pending ${st.pending ?? '—'}` : 'No fresh health report',
    load: tokens === null ? null : { tokensPerMin: tokens, runsPerMin: null, maxTokens: Math.max(35000, tokens), maxRuns: 60 },
    stats: waiting === null ? null : { at, waiting },
    telemetry: {
      metrics: [
        singleSample('tokens_per_min', 'Tokens / min', 'Tokens/m', 'tok/m', '#efb15c', tokens),
        ...latencyMetrics(t.turn_latency),
      ],
      events,
      logs: [],
    },
  };
}

/**
 * @param {object} raw  parsed console.json
 * @param {{ nowSec?: number }} [opts] host receipt time (seconds); default Date.now()/1000
 * @returns ObservabilitySnapshot (feed to ui.update)
 * @throws on stale, foreign, malformed or `error` exports
 */
export function consoleToSnapshot(raw, opts = {}) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) throw new Error('Console export must be an object');
  if (raw.version !== 1) throw new Error('Unsupported console export version');
  if ('error' in raw) throw new Error('Router metadata unavailable');
  const now = Number.isFinite(opts.nowSec) ? opts.nowSec : Date.now() / 1000;
  if (!Number.isInteger(raw.published_at) || now - raw.published_at > MAX_EXPORT_AGE_SEC || raw.published_at - now > 2) {
    throw new Error('Console export stale or invalid');
  }
  if (typeof raw.hub !== 'string' || !ID64.test(raw.hub)) throw new Error('Invalid hub identity');
  if (typeof raw.session !== 'string' || !ID64.test(raw.session)) throw new Error('Invalid producer session');
  if (!Array.isArray(raw.targets) || raw.targets.length < 1 || raw.targets.length > MAX_TARGETS) {
    throw new Error('Invalid target bound');
  }

  const seen = new Set();
  const devices = new Map(); // device id -> node
  const hubNode = {
    id: `hub:${raw.hub}`, segment: `Hub${short(raw.hub)}`, label: `Hub ${short(raw.hub)}`,
    kind: 'cogent', status: 'healthy', subtitle: '', children: [],
  };
  for (const t of raw.targets) {
    if (!t || typeof t !== 'object') throw new Error('Invalid target');
    if (typeof t.coglet !== 'string' || !COGLET.test(t.coglet) || seen.has(t.coglet)) throw new Error('Invalid target identity');
    if (typeof t.device !== 'string' || !ID64.test(t.device) || typeof t.connected !== 'boolean') throw new Error('Invalid target binding');
    seen.add(t.coglet);
    const node = targetNode(t, raw.published_at * 1000);
    let dev = devices.get(t.device);
    if (!dev) {
      dev = {
        id: `device:${t.device}`, segment: `Device${short(t.device)}`, label: `Device ${short(t.device)}`,
        kind: 'group', status: t.connected ? 'healthy' : 'unknown', subtitle: '', children: [],
      };
      devices.set(t.device, dev);
      hubNode.children.push(dev);
    }
    if (!t.connected) dev.status = 'unknown';
    dev.children.push(node);
  }

  // Roll up the numeric tok/m onto each device and the hub; unknown stays null.
  let hubTokens = null;
  for (const dev of devices.values()) {
    const vals = dev.children.map(c => c.load?.tokensPerMin).filter(v => v !== null && v !== undefined);
    if (vals.length) {
      const sum = vals.reduce((a, b) => a + b, 0);
      dev.load = { tokensPerMin: sum, runsPerMin: null, maxTokens: Math.max(35000, sum), maxRuns: 60 };
      dev.subtitle = `${sum} tok/m`;
      hubTokens = (hubTokens ?? 0) + sum;
    } else {
      dev.subtitle = '— tok/m';
    }
  }

  // Hub process CPU/RSS: explicit unknowns when absent (older routers).
  const cpu = num(raw.process?.cpu_pct);
  const rss = num(raw.process?.rss_bytes);
  hubNode.subtitle = `${hubTokens === null ? '— tok/m' : `${hubTokens} tok/m`} · CPU ${fmtPct(cpu)} · RSS ${fmtBytes(rss)}`;
  hubNode.description = 'Router process (read-only console export)';
  if (hubTokens !== null) hubNode.load = { tokensPerMin: hubTokens, runsPerMin: null, maxTokens: Math.max(35000, hubTokens), maxRuns: 60 };
  hubNode.telemetry = {
    metrics: [
      singleSample('tokens_per_min', 'Tokens / min', 'Tokens/m', 'tok/m', '#efb15c', hubTokens),
      singleSample('cpu_pct', 'Process CPU', 'CPU', '%', '#67c6e8', cpu),
      singleSample('rss_bytes', 'Process RSS', 'RSS', 'B', '#b698f5', rss),
    ],
    events: [], logs: [],
  };

  return {
    // A new producer session is a new scope: selection/camera reset, as a router restart should.
    scope: `console/${raw.hub}/${raw.session}`,
    brand: hubNode.label,
    live: true,
    root: hubNode,
    externals: [],
    substrates: [],
    edges: [],
  };
}
