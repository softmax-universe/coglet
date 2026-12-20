/** Generic multi-coglet Cogent fixture for standalone example.html & browser tests. */

function mkWindows(base, step) {
  const mk = (n, spanMin) => Array.from({ length: n }, (_, i) => ({
    t: `-${Math.round(((n - 1 - i) / Math.max(1, n - 1)) * spanMin)}m`,
    v: +(Math.max(0, base + Math.sin(i * 0.8 + step) * base * 0.22)).toFixed(1),
  }));
  return { '5m': mk(10, 5), '1h': mk(14, 60), '6h': mk(16, 360), '24h': mk(18, 1440) };
}

function mkTelemetry(addr, tok, runs, lat, extraEv = []) {
  return {
    patches: [{ id: 'patch-42', ts: '10:47:10Z', summary: 'Tune queue budget', author: 'fixture', status: 'verified', diff: '--- a/config.json\n+++ b/config.json\n@@ -1 +1 @@\n-{"budget":2}\n+{"budget":3}' }],
    memories: [{ id: 'memory-1', ts: '10:42:00Z', summary: 'Queue policy', content: 'Prefer ready tasks within the current budget.' }],
    metrics: [
      { key: 'tokens_per_min', label: 'Tokens / min', shortLabel: 'Tokens/m', unit: 'tok/m', color: '#efb15c', windows: mkWindows(tok, 1) },
      { key: 'runs_per_min', label: 'Step Runs / min', shortLabel: 'Runs/m', unit: 'runs/m', color: '#67c6e8', windows: mkWindows(runs, 2) },
      { key: 'latency_p95_ms', label: 'Step Latency p95', shortLabel: 'Latency p95', unit: 'ms', color: '#82dfb0', windows: mkWindows(lat, 3) },
      { key: 'inflight_depth', label: 'In-Flight', shortLabel: 'In-Flight', unit: 'items', color: '#b698f5', windows: mkWindows(Math.max(1, Math.round(runs / 6)), 4) },
    ],
    events: [
      ...extraEv,
      { ts: '10:51:42Z', ageMin: 1.2, kind: 'signal', type: 'step.committed', source: addr, summary: `Committed step (${runs} runs/m, ${tok} tok/m).`, payload: 'wal_epoch=1042 · status=healthy' },
      { ts: '10:47:10Z', ageMin: 5.8, kind: 'patch', type: 'patch.variant_verified', source: addr, summary: 'Verified Wasm variant hot-swap with zero guest traps.', payload: 'patch_gen=v2.4 · engine=wamr' },
      { ts: '10:40:05Z', ageMin: 12.9, kind: 'exception', type: 'exception.transient_absorbed', source: addr, summary: 'Absorbed transient step fault locally.', payload: 'retry_budget_remaining=2' },
    ],
    logs: [
      { ts: '10:51:42.120Z', ageMin: 1.2, level: 'INFO', source: addr, msg: 'step committed', fields: `runs_m=${runs} p95_ms=${lat}` },
      { ts: '10:48:03.004Z', ageMin: 4.9, level: 'WARN', source: addr, msg: 'inbox watermark near threshold', fields: 'depth=48 cap=64' },
      { ts: '10:44:19.882Z', ageMin: 8.7, level: 'DEBUG', source: addr, msg: 'wal checkpoint synced', fields: 'epoch=1042' },
    ],
  };
}

function mkDomain(id, seg, status, tok, runs) {
  const mkLeaf = (lid, lseg, lbl) => ({ id: `${id}.${lid}`, segment: lseg, label: lbl, kind: 'leaf', status: 'healthy', telemetry: mkTelemetry(`Acme.${seg}.${lseg}`, Math.round(tok * 0.1), +(runs * 0.2).toFixed(1), 4.2) });
  return {
    id, segment: seg, label: seg, kind: 'coglet', status, subtitle: `${runs} runs/m · ${tok} tok/m`,
    load: { tokensPerMin: tok, runsPerMin: runs, maxTokens: 35000, maxRuns: 60 },
    telemetry: mkTelemetry(`Acme.${seg}`, tok, runs, 14.5),
    children: [
      {
        id: `${id}.ctrl`, segment: 'Control', label: 'Control', kind: 'group', status,
        telemetry: mkTelemetry(`Acme.${seg}.Control`, Math.round(tok * 0.2), +(runs * 0.25).toFixed(1), 8.2),
        children: [
          {
            id: `${id}.exec`, segment: 'Executive', label: 'Executive', kind: 'coglet', status: 'healthy',
            description: 'Constitutional watchdog & canary Wasm variant swapper.',
            load: { tokensPerMin: 0, runsPerMin: 0.5, maxTokens: 10000, maxRuns: 20 },
            ioContract: {
              envelope: 'Surface02 CBOR / JSON · deadline=10s',
              requests: [{ name: 'policy.heartbeat', from: `${seg}.Control.Manager`, schema: '{ window_secs: u32, p95_ms: f32 }' }],
              responses: [{ name: 'Result<SwapReceipt, GuardErr>', to: 'Caller', schema: 'Ok({ generation: u64, sha256: Hex })' }],
              alarms: [{ name: 'exception.bounds_breached', target: 'External.OperatorCli', trigger: 'canary trap_count > 0', schema: '{ coglet: String, generation: u64 }' }],
            },
            telemetry: mkTelemetry(`Acme.${seg}.Control.Executive`, 0, 0.5, 2.4),
            children: [mkLeaf('wd', 'Watchdog', 'Watchdog'), mkLeaf('sw', 'Swapper', 'Variant Swapper'), mkLeaf('wal', 'Wal', 'Monotonic WAL')],
          },
          {
            id: `${id}.mgr`, cogletType: 'merge-queue', segment: 'Manager', label: 'Manager', kind: 'coglet', status,
            description: 'Policy envelopes, horizon forecasting & quota bargaining.',
            load: { tokensPerMin: Math.round(tok * 0.15), runsPerMin: 3.2, maxTokens: 15000, maxRuns: 20 },
            ioContract: {
              envelope: 'Surface02 CBOR · sole writer of policy_envelopes',
              requests: [{ name: 'metrics.rollup', from: `${seg}.Pipeline.Receiving`, schema: '{ tok_m: u64, runs_m: f32 }' }],
              responses: [{ name: 'policy.envelope_updated', to: `${seg}.Pipeline.Receiving`, schema: '{ max_inflight: u16, token_ceiling: u64 }' }],
              alarms: [{ name: 'exception.budget_exhausted', target: `${seg}.Control.Executive`, trigger: 'spend_24h >= daily_cap', schema: '{ cap_usd: f64 }' }],
            },
            telemetry: mkTelemetry(`Acme.${seg}.Control.Manager`, Math.round(tok * 0.15), 3.2, 24.0),
            children: [mkLeaf('fc', 'Forecaster', 'Horizon Forecaster'), mkLeaf('env', 'Envelopes', 'Envelope Controller')],
          },
        ],
      },
      {
        id: `${id}.pipe`, segment: 'Pipeline', label: 'Pipeline', kind: 'group', status: 'healthy',
        telemetry: mkTelemetry(`Acme.${seg}.Pipeline`, Math.round(tok * 0.8), +(runs * 0.75).toFixed(1), 18.5),
        children: [
          {
            id: `${id}.rcv`, segment: 'Receiving', label: 'Receiving', kind: 'coglet', status: 'healthy',
            description: 'Front-door admission gate: schema validation & sizing.',
            load: { tokensPerMin: Math.round(tok * 0.2), runsPerMin: +(runs * 0.3).toFixed(1), maxTokens: 15000, maxRuns: 30 },
            ioContract: {
              envelope: 'Surface02 CBOR / JSON · deadline=15s · 0 writes on fast-reject',
              requests: [
                { name: 'request.submit', from: 'External.OperatorCli', schema: '{\n  request_id: Uuid,\n  priority: u8,\n  spec: String\n}' },
                { name: 'policy.envelope_updated', from: `${seg}.Control.Manager`, schema: '{ max_inflight: u16, token_ceiling: u64 }' },
              ],
              responses: [
                { name: 'Result<AdmitReceipt, FastReject>', to: 'Caller (sync)', schema: 'Ok({ task_id: Uuid, size_class: "S" | "M" | "L" })' },
                { name: 'task.admitted', to: `${seg}.Pipeline.Runner`, schema: '{ task_id: Uuid, token_ceiling: u64 }' },
              ],
              alarms: [
                { name: 'exception.fast_reject', target: 'External.OperatorCli', trigger: 'request fails schema or admission floor', schema: '{ request_id: Uuid, code: String }' },
              ],
            },
            telemetry: mkTelemetry(`Acme.${seg}.Pipeline.Receiving`, Math.round(tok * 0.2), +(runs * 0.3).toFixed(1), 18.5),
            children: [mkLeaf('val', 'Validator', 'Schema Validator'), mkLeaf('sz', 'Sizer', 'Spec Sizer')],
          },
          {
            id: `${id}.run`, cogletType: 'llm-worker',
            sessions: [{ id: `${id}-session-1`, model: 'fixture-model', state: 'running', tokPerMin: 1200, startedAt: '2026-01-01T10:00:00Z' }],
            segment: 'Runner', label: 'Task Runner', kind: 'coglet', status: 'healthy',
            description: 'Executes admitted work items with deterministic WAL custody.',
            load: { tokensPerMin: Math.round(tok * 0.6), runsPerMin: +(runs * 0.45).toFixed(1), maxTokens: 30000, maxRuns: 40 },
            telemetry: mkTelemetry(`Acme.${seg}.Pipeline.Runner`, Math.round(tok * 0.6), +(runs * 0.45).toFixed(1), 32.0),
            children: [mkLeaf('disp', 'Dispatcher', 'Subtask Dispatcher'), mkLeaf('chk', 'Checkpointer', 'WAL Checkpointer')],
          },
        ],
      },
    ],
  };
}

export function createDemoSnapshot(scope = 'demo/acme/session-1') {
  return {
    scope,
    brand: 'Acme',
    live: true,
    root: {
      id: 'acme', segment: 'Acme', label: 'Acme', kind: 'cogent', status: 'healthy',
      subtitle: '48.2k tok/m · 82 runs/m',
      telemetry: mkTelemetry('Acme', 48200, 82, 16.4),
      children: [
        mkDomain('alpha', 'Alpha', 'healthy', 28400, 46),
        mkDomain('beta', 'Beta', 'attention', 19800, 36),
      ],
    },
    externals: [
      { id: 'ext.cli', segment: 'OperatorCli', label: 'Operator & CLI', kind: 'external', status: 'healthy', subtitle: 'submit · cancel · chat', telemetry: mkTelemetry('External.OperatorCli', 0, 6.4, 3.1) },
      { id: 'ext.patch', segment: 'VariantRegistry', label: 'Variant Registry', kind: 'external', status: 'healthy', subtitle: 'Wasm hot-swap patches', telemetry: mkTelemetry('External.VariantRegistry', 0, 1.9, 5.4) },
    ],
    substrates: [
      { id: 'sub.pool', segment: 'WorkerPool', label: 'Worker Pool', kind: 'substrate', status: 'healthy', subtitle: 'Sandboxed executors', telemetry: mkTelemetry('Substrate.WorkerPool', 48200, 42, 19.0) },
      { id: 'sub.llm', segment: 'LlmGateway', label: 'LLM Gateway', kind: 'substrate', status: 'healthy', subtitle: 'Metered inference', telemetry: mkTelemetry('Substrate.LlmGateway', 48200, 39, 410.0) },
    ],
    edges: [
      { id: 'e1', source: 'ext.cli', target: 'alpha.rcv', stream: 'data', label: 'request.submit', active: true, tier: 0 },
      { id: 'e2', source: 'ext.cli', target: 'beta.rcv', stream: 'data', label: 'request.submit', active: true, tier: 0 },
      { id: 'e3', source: 'ext.patch', target: 'alpha.exec', stream: 'patches', label: 'patch.variant_bundle', active: true, tier: 0 },
      { id: 'e4', source: 'ext.patch', target: 'beta.exec', stream: 'patches', label: 'patch.variant_bundle', active: true, tier: 0 },
      { id: 'e5', source: 'alpha.mgr', target: 'alpha.rcv', stream: 'policy', label: 'policy.envelope_updated', active: true, tier: 1 },
      { id: 'e6', source: 'alpha.rcv', target: 'alpha.run', stream: 'data', label: 'task.admitted', active: true, tier: 1 },
      { id: 'e7', source: 'alpha.exec', target: 'alpha.run', stream: 'patches', label: 'patch.swap_variant', active: true, tier: 1 },
      { id: 'e8', source: 'alpha.run', target: 'alpha.exec', stream: 'exceptions', label: 'exception.trap_escalated', active: true, tier: 1 },
      { id: 'e9', source: 'alpha.run', target: 'sub.pool', stream: 'data', label: 'pool.dispatch', active: true, tier: 0 },
      { id: 'e10', source: 'beta.run', target: 'sub.llm', stream: 'data', label: 'llm.complete', active: true, tier: 0 },
      { id: 'e11', source: 'beta.mgr', target: 'beta.exec', stream: 'exceptions', label: 'exception.budget_exhausted', active: true, tier: 1 },
      { id: 'e12', source: 'beta.rcv', target: 'beta.run', stream: 'data', label: 'task.admitted', active: true, tier: 1 },
    ],
  };
}

/** Example producers return data descriptors only, not markup or DOM nodes. */
export const demoCogletViews = {
  'merge-queue': {
    cardBadges: node => [{ type: 'pills', items: ['merge-queue', node.status] }],
    inspectorSections: node => [
      { type: 'kv', title: 'Merge queue', items: [['Address', node.address], ['Policy', 'HEADGREEN']] },
      { type: 'table', columns: ['Queue', 'State'], rows: [['fixture/ready', node.status]] },
      { type: 'action', id: 'inspect-queue', label: 'Inspect queue' },
    ],
  },
  'llm-worker': {
    cardBadges: node => [{ type: 'pills', items: ['llm-worker', `${node.sessions.length} sessions`] }],
    inspectorSections: node => [
      { type: 'kv', title: 'LLM worker', items: [['Status', node.status]] },
      { type: 'sparkline', title: 'Fixture throughput', values: [800, 1000, 900, 1200], color: '#67c6e8' },
      { type: 'table', columns: ['Session', 'Model', 'State'], rows: node.sessions.map(s => [s.id, s.model, s.state]) },
    ],
  },
};
