import type {
  AdapterMount,
  CogletNode,
  DataSourceMode,
  FileEntry,
  MessageEvent,
  ObservatoryState,
  RuntimeNode,
  StepCommit,
} from './types';

export interface RawTraceEvent {
  correlation_id?: string;
  kind: string;
  logical_time?: number;
  payload?: Record<string, unknown>;
  seq?: number;
  source?: string;
}

export interface RawTraceRecord {
  version?: string;
  trace_id?: string;
  coglet: string;
  step: number;
  logical_time?: number;
  status?: 'committed' | 'aborted';
  output_hash?: string;
  record_hash?: string;
  events?: RawTraceEvent[];
  engine?: { build?: string; policy?: string };
  output_files?: Record<string, string>;
  data?: Record<string, string>;
}

export interface ParsedRealTrace {
  id: string;
  label: string;
  sourcePath: string;
  mode: DataSourceMode;
  records: RawTraceRecord[];
}

function decodeHexOrUtf8(raw: string): string {
  if (raw.length > 0 && raw.length % 2 === 0 && /^[0-9a-fA-F]+$/.test(raw)) {
    try {
      const bytes = new Uint8Array(raw.length / 2);
      for (let i = 0; i < raw.length; i += 2) {
        bytes[i / 2] = parseInt(raw.slice(i, i + 2), 16);
      }
      const decoded = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
      // Pretty-format single-line JSONL entries slightly for readability while preserving lines
      return decoded;
    } catch {
      return raw;
    }
  }
  return raw;
}

function shortId(id: string): string {
  if (id.includes(':')) {
    const [prefix, rest] = id.split(':', 2);
    if (rest.length > 12) return `${prefix}:${rest.slice(0, 8)}…${rest.slice(-4)}`;
  }
  return id.length > 22 ? `${id.slice(0, 12)}…${id.slice(-4)}` : id;
}

export function parseTracePayload(
  rawJson: unknown,
  meta: { id: string; label: string; sourcePath: string; mode: DataSourceMode },
): ParsedRealTrace {
  if (!rawJson || typeof rawJson !== 'object') {
    throw new Error('Trace file must be a JSON object with a "records" array.');
  }
  const obj = rawJson as Record<string, unknown>;
  const recs = Array.isArray(obj.records) ? obj.records : null;
  if (!recs || recs.length === 0) {
    throw new Error('No committed records found in trace payload.');
  }
  const validRecords: RawTraceRecord[] = recs
    .filter((r): r is RawTraceRecord => Boolean(r && typeof r === 'object' && typeof (r as RawTraceRecord).coglet === 'string'))
    .sort((a, b) => (a.step ?? 0) - (b.step ?? 0));

  if (validRecords.length === 0) {
    throw new Error('Trace records are missing required "coglet" and "step" fields.');
  }

  return {
    id: meta.id,
    label: meta.label,
    sourcePath: meta.sourcePath,
    mode: meta.mode,
    records: validRecords,
  };
}

export function buildStateFromRealTrace(
  trace: ParsedRealTrace,
  targetIndex: number,
): ObservatoryState {
  const maxIdx = Math.max(0, trace.records.length - 1);
  const clampedIdx = Math.max(0, Math.min(maxIdx, targetIndex));
  const slice = trace.records.slice(0, clampedIdx + 1);
  const latest = slice[slice.length - 1];

  // Collect distinct coglets & observed event sources from the real records
  const cogletIds = Array.from(new Set(trace.records.map((r) => r.coglet)));
  const observedSources = Array.from(
    new Set(
      slice.flatMap((r) => (r.events ?? []).map((e) => e.source).filter((s): s is string => Boolean(s && s.startsWith('surface:')))),
    ),
  );

  // Extract latest Gridbot observation if present in real events
  let gridPos = { x: 0, y: 0 };
  let gridGoal = { x: 6, y: 5 };
  let hasGridbot = false;
  let gridDone = false;

  for (const r of slice) {
    for (const ev of r.events ?? []) {
      if (ev.kind === 'sim.gridbot_state' && ev.payload) {
        hasGridbot = true;
        if (typeof ev.payload.x === 'number' && typeof ev.payload.y === 'number') {
          gridPos = { x: ev.payload.x, y: ev.payload.y };
        }
        if (typeof ev.payload.goal_x === 'number' && typeof ev.payload.goal_y === 'number') {
          gridGoal = { x: ev.payload.goal_x, y: ev.payload.goal_y };
        }
        if (typeof ev.payload.done === 'boolean') {
          gridDone = ev.payload.done;
        }
      }
    }
  }

  const adapters: Record<string, AdapterMount> = {};
  const adapterIds: string[] = [];

  for (const src of observedSources) {
    const adpId = `obs.${src.slice(0, 18)}`;
    adapterIds.push(adpId);
    const evKinds = Array.from(
      new Set(
        slice.flatMap((r) =>
          (r.events ?? []).filter((e) => e.source === src).map((e) => e.kind),
        ),
      ),
    );
    adapters[adpId] = {
      id: adpId,
      runtimeId: 'trace-runtime',
      mountPath: `/observed/${shortId(src)}`,
      label: hasGridbot ? 'Gridbot M2 Surface (Observed)' : `Surface ${shortId(src)}`,
      summary: `Real event provenance recorded in trace (${src})`,
      events: evKinds,
      reads: [],
      actions: [],
      grantedCoglets: Object.fromEntries(cogletIds.map((cid) => [cid, evKinds])),
      status: 'mounted',
    };
  }

  if (adapterIds.length === 0) {
    const fallbackId = 'obs.sandbox';
    adapterIds.push(fallbackId);
    adapters[fallbackId] = {
      id: fallbackId,
      runtimeId: 'trace-runtime',
      mountPath: '/sandbox/stdio',
      label: 'cogletd --sandbox-stdio',
      summary: 'Explicit local sandbox events (no external surface sources recorded)',
      events: Array.from(new Set(slice.flatMap((r) => (r.events ?? []).map((e) => e.kind)))),
      reads: [],
      actions: [],
      grantedCoglets: Object.fromEntries(cogletIds.map((cid) => [cid, ['runtime.manage_step']])),
      status: 'mounted',
    };
  }

  const coglets: Record<string, CogletNode> = {};
  const messages: MessageEvent[] = [];
  const activeMessageIds: string[] = [];

  for (const cid of cogletIds) {
    const myRecords = slice.filter((r) => r.coglet === cid);
    const cur = myRecords[myRecords.length - 1] ?? latest;
    const prevRec = myRecords.length > 1 ? myRecords[myRecords.length - 2] : null;
    const prevFiles = prevRec?.output_files ?? prevRec?.data ?? {};
    const curFilesRaw = cur.output_files ?? cur.data ?? {};

    const files: Record<string, FileEntry> = {};
    for (const [rawPath, rawVal] of Object.entries(curFilesRaw)) {
      const cleanPath = rawPath.replace(/^\//, '');
      const decoded = decodeHexOrUtf8(String(rawVal));
      const existedBefore = Object.prototype.hasOwnProperty.call(prevFiles, rawPath);
      const changedNow = !existedBefore || prevFiles[rawPath] !== rawVal;
      files[cleanPath] = {
        path: cleanPath,
        section: cleanPath.startsWith('data/') ? 'data' : 'logs',
        content: decoded || '(empty file)',
        sizeBytes: decoded.length,
        modifiedAtStep: changedNow ? clampedIdx + 1 : undefined,
        isNew: !existedBefore,
      };
    }

    if (Object.keys(files).length === 0) {
      files['data/empty'] = {
        path: 'data/empty',
        section: 'data',
        content: '(No /data files exported on this step; /code and private blobs omitted per trace security boundary)',
        sizeBytes: 0,
      };
    }

    const commits: StepCommit[] = [...myRecords].reverse().map((r, i, arr) => {
      const parent = arr[i + 1]?.output_hash ?? '000000000000';
      const evKinds = (r.events ?? []).map((e) => e.kind).join(', ') || 'step';
      return {
        step: r.step,
        treeHash: r.output_hash ?? 'unknown',
        parentHash: parent,
        inputSummary: `${evKinds} (record ${(r.record_hash ?? '').slice(0, 10)})`,
        status: r.status === 'aborted' ? 'aborted' : 'committed',
        logicalTime: r.logical_time ?? r.step,
        durationMs: 0,
        stagedEffects: [],
      };
    });

    const enginePolicy = cur.engine?.policy ?? 'wamr';
    const engineKind = enginePolicy.toLowerCase().includes('wasmtime') ? 'Wasmtime' : 'WAMR';
    const subscribed = Array.from(
      new Set(myRecords.flatMap((r) => (r.events ?? []).map((e) => e.kind))),
    );

    coglets[cid] = {
      id: cid,
      runtimeId: 'trace-runtime',
      label: hasGridbot ? 'Gridbot WAMR Guest' : `WAMR Guest ${shortId(cid)}`,
      role: `Real recorded coglet · engine ${enginePolicy}`,
      kind: 'app',
      engine: engineKind,
      status: 'running',
      step: cur.step,
      treeHash: cur.output_hash ?? 'unknown',
      policyHash: (cur.engine?.build ?? 'pinned').slice(0, 10),
      manifest: {
        subscribes: subscribed,
        needs: [],
        owns: [],
        budgets: { computeUnits: 500000, memoryMb: 64, timeMs: 50, maxEvents: 16 },
      },
      usage: {
        computePct: 28,
        memoryMb: 12.0,
        lastStepMs: 0,
      },
      inboxCount: (files['data/inbox.jsonl']?.content.split('\n').filter(Boolean).length) ?? 0,
      heldMessages: [],
      checkInCadenceSec: 0,
      checkInRemainingSec: 0,
      files,
      commits,
      patches: [],
      logs: commits.slice(0, 12).map((cm) => ({
        time: `t=${cm.logicalTime}`,
        level: cm.status === 'aborted' ? 'error' : 'info',
        message: `step #${cm.step} ${cm.status} · tree=${cm.treeHash.slice(0, 12)} · ${cm.inputSummary}`,
        step: cm.step,
      })),
    };
  }

  // Convert real recorded events into Message Bus items
  for (let i = 0; i < slice.length; i++) {
    const r = slice[i];
    for (const ev of r.events ?? []) {
      const msgId = `real_ev_${r.step}_${ev.seq ?? 0}_${ev.kind}`;
      const isLatest = i === slice.length - 1;
      messages.unshift({
        id: msgId,
        correlationId: ev.correlation_id ?? `step_${r.step}`,
        stepIndex: r.step,
        timestamp: `t=${ev.logical_time ?? r.logical_time ?? r.step}`,
        channel: ev.kind.startsWith('runtime.') ? 'manage' : 'frontend',
        opName: ev.kind,
        fromId: shortId(ev.source ?? 'runtime'),
        toId: shortId(r.coglet),
        fromRuntime: 'trace-surface',
        toRuntime: 'trace-runtime',
        summary:
          ev.kind === 'sim.gridbot_state' && ev.payload
            ? `Gridbot (${ev.payload.x},${ev.payload.y}) → goal (${ev.payload.goal_x},${ev.payload.goal_y}) · done=${String(ev.payload.done)}`
            : `seq=${ev.seq ?? 0} · tree=${(r.output_hash ?? '').slice(0, 10)}`,
        payload: ev.payload ?? {},
        deliveryState: 'delivered',
      });
      if (isLatest) activeMessageIds.push(msgId);
    }
  }

  const runtimes: Record<string, RuntimeNode> = {
    'trace-runtime': {
      id: 'trace-runtime',
      label: hasGridbot ? 'WAMR Gridbot Runtime (Real Trace)' : 'WAMR Sandbox Runtime (Real Trace)',
      subtitle: `${latest.engine?.policy ?? 'wamr'} · trace ${(latest.trace_id ?? '').slice(0, 12)}`,
      deviceKind: hasGridbot ? 'universe' : 'hosted',
      location: trace.mode === 'live-observer' ? 'LIVE COGLETD' : 'REAL EXPORT',
      runner: 'cogletd (hot path)',
      status: 'online',
      hubRouterId: cogletIds[0],
      hubOptimizerId: cogletIds[0],
      position: { x: 260, y: 120 },
      unforgedNamespace: `trace://${(latest.trace_id ?? 'local').slice(0, 16)}`,
      adapterIds,
      cogletIds,
    },
  };

  const latestEventsDesc =
    (latest.events ?? []).map((e) => e.kind).join(', ') || 'committed step';

  return {
    provenance: {
      mode: trace.mode,
      label: trace.mode === 'live-observer' ? 'LIVE · COGLETD' : 'REAL TRACE · WAMR',
      detail: `${trace.label} · ${trace.records.length} recorded steps · engine ${latest.engine?.policy ?? 'wamr'}`,
      sourcePath: trace.sourcePath,
    },
    scenarioId: trace.id,
    stepIndex: clampedIdx + 1,
    totalStepsOverride: trace.records.length,
    logicalTime: latest.logical_time ?? latest.step,
    narrativeTitle: `Real Step #${latest.step} (${latest.status ?? 'committed'}) — ${latestEventsDesc}`,
    narrativeBody: hasGridbot
      ? `Recorded WAMR Gridbot state (${gridPos.x},${gridPos.y}) → goal (${gridGoal.x},${gridGoal.y})${gridDone ? ' · GOAL REACHED' : ''} · tree ${(latest.output_hash ?? '').slice(0, 14)}…`
      : `Real child-cogletd commit · state tree ${(latest.output_hash ?? '').slice(0, 16)}… · record ${(latest.record_hash ?? '').slice(0, 12)}…`,
    presence: {
      known: false,
      cogentId: (latest.trace_id ?? 'trace').slice(0, 14),
      cogentName: trace.label,
      owner: 'local operator',
      attention: '',
      present: [],
      limit: 4,
      revision: 0,
    },
    runtimes,
    adapters,
    coglets,
    peerLinks: [],
    messages,
    activeMessageIds,
    telemetry: {
      macFaceExpression: 'idle',
      phoneFaceExpression: 'idle',
      voiceTranscript: null,
      voiceActive: false,
      blenderHasTorus: false,
      blenderStatus: 'Not present in this trace',
      dogAlert: null,
      dogPatrolZone: 'Not present in this trace',
      factoryTicketState: 'done',
      factoryTicketLabel: `${latest.engine?.policy ?? 'WAMR'} · step #${latest.step} · ${(latest.output_hash ?? '').slice(0, 12)}`,
      gridbotPos: gridPos,
      gridbotGoal: gridGoal,
    },
    toast: null,
  };
}
