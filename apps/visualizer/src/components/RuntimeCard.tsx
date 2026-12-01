import { useState } from 'react';
import {
  Bot,
  Brain,
  Cpu,
  Database,
  Eye,
  Factory,
  GitBranch,
  HardDrive,
  Maximize2,
  Minimize2,
  Radio,
  Sparkles,
  WifiOff,
  Wrench,
} from 'lucide-react';
import { getCogletPresenceRole, getRuntimePresenceSummary } from '../model/engine';
import type {
  CogletKind,
  CogletNode,
  ObservatoryState,
  RuntimeNode,
  SelectionTarget,
} from '../model/types';
import type { ContextMenuState } from './ContextMenu';
import { DeviceStageIllustration } from './DeviceVisuals';

function CogletKindBadge({ kind }: { kind: CogletKind }) {
  const map: Record<CogletKind, { bg: string; color: string; icon: React.ReactNode }> = {
    router: { bg: 'rgba(135,239,188,0.14)', color: '#87EFBC', icon: <Radio size={13} /> },
    optimizer: { bg: 'rgba(255,143,107,0.15)', color: '#FF8F6B', icon: <Sparkles size={13} /> },
    face: { bg: 'rgba(135,239,188,0.18)', color: '#87EFBC', icon: <Bot size={13} /> },
    app: { bg: 'rgba(99,210,245,0.15)', color: '#63D2F5', icon: <Cpu size={13} /> },
    controller: { bg: 'rgba(245,183,126,0.15)', color: '#F5B77E', icon: <Wrench size={13} /> },
    factory: { bg: 'rgba(184,152,248,0.16)', color: '#B898F8', icon: <Factory size={13} /> },
    memory: { bg: 'rgba(184,152,248,0.16)', color: '#B898F8', icon: <Brain size={13} /> },
    database: { bg: 'rgba(99,210,245,0.14)', color: '#63D2F5', icon: <Database size={13} /> },
  };
  const cfg = map[kind];
  return (
    <span className="coglet-kind-icon" style={{ background: cfg.bg, color: cfg.color }}>
      {cfg.icon}
    </span>
  );
}

interface RuntimeCardProps {
  runtime: RuntimeNode;
  state: ObservatoryState;
  expanded: boolean;
  selection: SelectionTarget;
  presenceOverlayOn: boolean;
  onToggleExpand: (runtimeId: string) => void;
  onSelect: (target: SelectionTarget) => void;
  onInspect: (target: SelectionTarget) => void;
  onContextMenu: (menu: ContextMenuState) => void;
  onTogglePresence: (cogletId: string) => void;
  onTogglePartition: (runtimeId: string) => void;
  onStartDrag: (runtimeId: string, e: React.PointerEvent) => void;
}

export function RuntimeCard({
  runtime,
  state,
  expanded,
  selection,
  presenceOverlayOn,
  onToggleExpand,
  onSelect,
  onInspect,
  onContextMenu,
  onTogglePresence,
  onTogglePartition,
  onStartDrag,
}: RuntimeCardProps) {
  const [hoveredAdapterId, setHoveredAdapterId] = useState<string | null>(null);
  const presenceSummary = getRuntimePresenceSummary(state, runtime.id);
  const hasPresence = presenceOverlayOn && (presenceSummary.hasAttention || presenceSummary.presentCount > 0);
  const isPartitioned = runtime.status === 'partitioned';
  const isSelected = selection?.kind === 'runtime' && selection.id === runtime.id;

  const coglets: CogletNode[] = runtime.cogletIds
    .map((id) => state.coglets[id])
    .filter(Boolean);
  const adapters = runtime.adapterIds.map((id) => state.adapters[id]).filter(Boolean);

  const hoveredAdapter = hoveredAdapterId ? state.adapters[hoveredAdapterId] : null;
  const grantedByHovered = new Set(Object.keys(hoveredAdapter?.grantedCoglets ?? {}));

  const stageHeadline = (() => {
    if (runtime.deviceKind === 'mac') return state.telemetry.blenderStatus;
    if (runtime.deviceKind === 'hosted') {
      return state.telemetry.factoryTicketLabel ?? 'Factory idle · Memory 48 notes · CAOS warm';
    }
    if (runtime.deviceKind === 'dog') return state.telemetry.dogPatrolZone;
    if (runtime.deviceKind === 'phone') return 'iOS Embedded Pod · Standby Voice Companion';
    return `Gridbot M2 · Robot (${state.telemetry.gridbotPos.x},${state.telemetry.gridbotPos.y}) → Goal (${state.telemetry.gridbotGoal.x},${state.telemetry.gridbotGoal.y})`;
  })();

  return (
    <section
      className={[
        'runtime-card',
        expanded ? 'expanded' : '',
        isSelected ? 'selected' : '',
        hasPresence ? 'has-presence' : '',
        isPartitioned ? 'partitioned' : '',
      ]
        .filter(Boolean)
        .join(' ')}
      style={{ left: runtime.position.x, top: runtime.position.y }}
      data-runtime={runtime.id}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        if ((e.target as HTMLElement).closest('button, .coglet-module, .adapter-card')) return;
        onStartDrag(runtime.id, e);
      }}
      onClick={(e) => {
        e.stopPropagation();
        onSelect({ kind: 'runtime', id: runtime.id });
      }}
      onDoubleClick={(e) => {
        e.stopPropagation();
        onInspect({ kind: 'runtime', id: runtime.id });
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onSelect({ kind: 'runtime', id: runtime.id });
        onContextMenu({
          x: e.clientX,
          y: e.clientY,
          target: { kind: 'runtime', id: runtime.id },
        });
      }}
    >
      {isPartitioned ? (
        <div className="runtime-partition-strip">
          <span>● PARTITIONED · LOCAL AUTONOMOUS LOOP</span>
          <span>PEERS OFFLINE</span>
        </div>
      ) : hasPresence ? (
        <div className="runtime-presence-strip">
          <span>
            ◉ {presenceSummary.hasAttention ? 'ATTENDING HUB' : 'COGENT PRESENT'}
            {presenceSummary.presentCount > 0 ? ` · ${presenceSummary.presentCount} PRESENT` : ''}
          </span>
          <span>FAST LOOP</span>
        </div>
      ) : null}

      <div className="runtime-header">
        <div className="runtime-title-group">
          <div className="runtime-title-row">
            <span className="runtime-title">{runtime.label}</span>
            <span className="micro-tag mint">{runtime.location}</span>
          </div>
          <div className="runtime-subtitle">{runtime.subtitle}</div>
        </div>

        <div className="runtime-actions">
          <button
            type="button"
            className={`mini-pill-btn ${isPartitioned ? 'danger' : ''}`}
            title={isPartitioned ? 'Reconnect peer links' : 'Simulate network partition'}
            onClick={(e) => {
              e.stopPropagation();
              onTogglePartition(runtime.id);
            }}
          >
            <WifiOff size={11} />
            {isPartitioned ? 'Heal' : 'Net'}
          </button>
          <button
            type="button"
            className={`mini-pill-btn ${expanded ? 'xray-on' : ''}`}
            title={expanded ? 'Collapse to Macro view' : 'Expand Runtime X-Ray internals'}
            onClick={(e) => {
              e.stopPropagation();
              onToggleExpand(runtime.id);
            }}
          >
            {expanded ? <Minimize2 size={11} /> : <Maximize2 size={11} />}
            {expanded ? 'Macro' : 'X-Ray'}
          </button>
        </div>
      </div>

      {!expanded ? (
        <div className="runtime-macro-body">
          <div className="device-stage">
            <DeviceStageIllustration
              deviceKind={runtime.deviceKind}
              telemetry={state.telemetry}
              partitioned={isPartitioned}
            />
            <div className="device-stage-meta">
              <div className="device-stage-status">{stageHeadline}</div>

              {runtime.deviceKind === 'mac' && state.telemetry.voiceTranscript && (
                <div className="device-stage-transcript">{state.telemetry.voiceTranscript}</div>
              )}

              {runtime.deviceKind === 'dog' && state.telemetry.dogAlert && (
                <div className="device-stage-alert">{state.telemetry.dogAlert}</div>
              )}

              <div className="device-stage-tags">
                <span className="micro-tag cyan">{adapters.length} /net/ adapters</span>
                <span className="micro-tag violet">{coglets.length} coglets</span>
                {presenceSummary.heldCount > 0 && (
                  <span className="micro-tag orange">{presenceSummary.heldCount} held</span>
                )}
              </div>
            </div>
          </div>

          <div className="macro-coglet-strip">
            {coglets.map((c) => {
              const role = presenceOverlayOn ? getCogletPresenceRole(state, c.id) : 'absent';
              const cogSelected = selection?.kind === 'coglet' && selection.id === c.id;
              return (
                <button
                  key={c.id}
                  type="button"
                  className={[
                    'macro-coglet-chip',
                    cogSelected ? 'selected' : '',
                    role !== 'absent' ? `role-${role}` : '',
                  ]
                    .filter(Boolean)
                    .join(' ')}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelect({ kind: 'coglet', id: c.id });
                  }}
                  onDoubleClick={(e) => {
                    e.stopPropagation();
                    onInspect({ kind: 'coglet', id: c.id });
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    onSelect({ kind: 'coglet', id: c.id });
                    onContextMenu({
                      x: e.clientX,
                      y: e.clientY,
                      target: { kind: 'coglet', id: c.id },
                    });
                  }}
                  title="Double-click to inspect · Right-click for actions"
                >
                  <span
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: '50%',
                      background:
                        c.status === 'paused'
                          ? '#F5B77E'
                          : role !== 'absent'
                            ? '#F5B77E'
                            : '#87EFBC',
                    }}
                  />
                  <span>{c.label}</span>
                  <span className="chip-step">#{c.step}</span>
                  {c.heldMessages.length > 0 && (
                    <span className="chip-held">{c.heldMessages.length}h</span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      ) : (
        <div className="xray-layout">
          {/* Left Rail: Mounted /net/ Adapters */}
          <div className="xray-rail">
            <div className="xray-section-label">
              <span>Mounted Adapters</span>
              <span>/net/</span>
            </div>
            {adapters.map((adp) => {
              const adpSelected = selection?.kind === 'adapter' && selection.id === adp.id;
              const grantCount = Object.keys(adp.grantedCoglets).length;
              return (
                <button
                  key={adp.id}
                  type="button"
                  className={`adapter-card ${adpSelected ? 'selected' : ''} ${
                    hoveredAdapterId === adp.id ? 'grant-active' : ''
                  }`}
                  onMouseEnter={() => setHoveredAdapterId(adp.id)}
                  onMouseLeave={() => setHoveredAdapterId(null)}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelect({ kind: 'adapter', id: adp.id });
                  }}
                  onDoubleClick={(e) => {
                    e.stopPropagation();
                    onInspect({ kind: 'adapter', id: adp.id });
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    onSelect({ kind: 'adapter', id: adp.id });
                    onContextMenu({
                      x: e.clientX,
                      y: e.clientY,
                      target: { kind: 'adapter', id: adp.id },
                    });
                  }}
                  title="Double-click to inspect · Right-click for actions"
                >
                  <div className="adapter-mount">{adp.mountPath}</div>
                  <div className="adapter-name">{adp.label}</div>
                  <div className="adapter-grants-row">
                    <span className="grant-pill">{adp.events.length} ev</span>
                    <span className="grant-pill">{adp.actions.length} act</span>
                    <span className="grant-pill">{grantCount} grant{grantCount === 1 ? '' : 's'}</span>
                  </div>
                </button>
              );
            })}
          </div>

          {/* Right Bay: Hub + Workload Coglet Modules */}
          <div className="xray-coglets-col">
            <div className="xray-section-label">
              <span>Local Hub (Router + Optimizer) & Coglets</span>
              <span>{runtime.runner}</span>
            </div>
            <div className="xray-coglet-grid">
              {coglets.map((c) => {
                const role = presenceOverlayOn ? getCogletPresenceRole(state, c.id) : 'absent';
                const cogSelected = selection?.kind === 'coglet' && selection.id === c.id;
                const grantLit = grantedByHovered.has(c.id);
                return (
                  <div
                    key={c.id}
                    role="button"
                    tabIndex={0}
                    className={[
                      'coglet-module',
                      cogSelected ? 'selected' : '',
                      role !== 'absent' ? `role-${role}` : '',
                      grantLit ? 'grant-highlighted' : '',
                      c.status === 'paused' ? 'status-paused' : '',
                    ]
                      .filter(Boolean)
                      .join(' ')}
                    onClick={(e) => {
                      e.stopPropagation();
                      onSelect({ kind: 'coglet', id: c.id });
                    }}
                    onDoubleClick={(e) => {
                      e.stopPropagation();
                      onInspect({ kind: 'coglet', id: c.id });
                    }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      onSelect({ kind: 'coglet', id: c.id });
                      onContextMenu({
                        x: e.clientX,
                        y: e.clientY,
                        target: { kind: 'coglet', id: c.id },
                      });
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        onInspect({ kind: 'coglet', id: c.id });
                      } else if (e.key === ' ') {
                        e.preventDefault();
                        onSelect({ kind: 'coglet', id: c.id });
                      }
                    }}
                    title="Double-click to inspect · Right-click for actions"
                  >
                    <div className="coglet-mod-top">
                      <CogletKindBadge kind={c.kind} />
                      <div className="coglet-mod-title">
                        <div className="coglet-mod-name">{c.label}</div>
                        <div className="coglet-mod-id">{c.id}</div>
                      </div>
                      <button
                        type="button"
                        className={`presence-toggle-dot ${
                          role === 'attention'
                            ? 'is-attention'
                            : role === 'present'
                              ? 'is-present'
                              : ''
                        }`}
                        title={
                          role === 'attention'
                            ? 'Attending router (implicitly present)'
                            : role === 'present'
                              ? 'Remove from presence'
                              : 'Bring into presence (ADR-0036)'
                        }
                        onClick={(e) => {
                          e.stopPropagation();
                          onTogglePresence(c.id);
                        }}
                      >
                        <Eye size={11} />
                      </button>
                    </div>

                    <div className="coglet-mod-metrics">
                      <span className="micro-tag">{c.engine}</span>
                      <span>step #{c.step}</span>
                      <span style={{ color: '#B898F8' }}>{c.treeHash.slice(0, 7)}</span>
                      {c.heldMessages.length > 0 && (
                        <span className="chip-held">{c.heldMessages.length} held</span>
                      )}
                      {c.status === 'paused' && <span className="micro-tag amber">PAUSED</span>}
                    </div>

                    <div className="compute-bar-track" title={`Compute budget: ${c.usage.computePct}%`}>
                      <div
                        className="compute-bar-fill"
                        style={{ width: `${c.usage.computePct}%` }}
                      />
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      )}

      <div className="runtime-unforged-bar">
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, minWidth: 0 }}>
          <GitBranch size={11} style={{ color: '#B898F8', flexShrink: 0 }} />
          <code>{runtime.unforgedNamespace}</code>
        </span>
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, flexShrink: 0 }}>
          <HardDrive size={11} />
          {runtime.cogletIds.length} refs
        </span>
      </div>
    </section>
  );
}
