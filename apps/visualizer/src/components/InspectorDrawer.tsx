import { useEffect, useMemo, useState } from 'react';
import {
  BellRing,
  CheckCircle2,
  Eye,
  FileCode2,
  GitCommitHorizontal,
  Pause,
  Play,
  Radio,
  Send,
  ShieldCheck,
  Sparkles,
  StepForward,
  WifiOff,
  X,
} from 'lucide-react';
import { getCogletPresenceRole } from '../model/engine';
import type { CogletNode, ObservatoryState, SelectionTarget } from '../model/types';
import type { CogletInspectorTab } from './ContextMenu';

interface InspectorDrawerProps {
  state: ObservatoryState;
  selection: SelectionTarget;
  initialTab?: CogletInspectorTab;
  busOpen: boolean;
  onClose: () => void;
  onSelect: (target: SelectionTarget) => void;
  onTogglePresence: (cogletId: string) => void;
  onSetAttention: (routerCogletId: string) => void;
  onRequestPresence: (cogletId: string) => void;
  onFlushCheckIn: (cogletId?: string) => void;
  onTogglePauseCoglet: (cogletId: string) => void;
  onStepCogletOnce: (cogletId: string) => void;
  onPushPatch: (cogletId: string) => void;
  onTogglePartition: (runtimeId: string) => void;
}

function CogletInspector({
  coglet,
  state,
  initialTab,
  onSelect,
  onTogglePresence,
  onSetAttention,
  onRequestPresence,
  onFlushCheckIn,
  onTogglePauseCoglet,
  onStepCogletOnce,
  onPushPatch,
}: {
  coglet: CogletNode;
  state: ObservatoryState;
  initialTab?: CogletInspectorTab;
  onSelect: (target: SelectionTarget) => void;
  onTogglePresence: (cogletId: string) => void;
  onSetAttention: (routerCogletId: string) => void;
  onRequestPresence: (cogletId: string) => void;
  onFlushCheckIn: (cogletId?: string) => void;
  onTogglePauseCoglet: (cogletId: string) => void;
  onStepCogletOnce: (cogletId: string) => void;
  onPushPatch: (cogletId: string) => void;
}) {
  const [tab, setTab] = useState<CogletInspectorTab>(initialTab ?? 'anatomy');
  useEffect(() => {
    if (initialTab) setTab(initialTab);
  }, [initialTab, coglet.id]);
  const fileEntries = useMemo(() => Object.values(coglet.files), [coglet.files]);
  const [selectedPath, setSelectedPath] = useState<string>('data/inbox.jsonl');

  const activeFile = coglet.files[selectedPath] ?? fileEntries[0];
  const role = getCogletPresenceRole(state, coglet.id);
  const runtime = state.runtimes[coglet.runtimeId];

  const grantedAdapters = useMemo(
    () =>
      Object.values(state.adapters).filter(
        (adp) => adp.runtimeId === coglet.runtimeId && Boolean(adp.grantedCoglets[coglet.id]),
      ),
    [state.adapters, coglet.runtimeId, coglet.id],
  );

  return (
    <>
      <div className="inspector-tabs">
        {(
          [
            ['anatomy', 'Anatomy'],
            ['fs', `Files (${fileEntries.length})`],
            ['commits', `Commits (${coglet.commits.length})`],
            ['manage', 'Manage Port'],
          ] as const
        ).map(([key, label]) => (
          <button
            key={key}
            type="button"
            className={`inspector-tab ${tab === key ? 'active' : ''}`}
            onClick={() => setTab(key)}
          >
            {label}
          </button>
        ))}
      </div>

      <div className="inspector-body">
        {tab === 'anatomy' && (
          <>
            <div className="inspector-section">
              <div className="inspector-label">Presence & Attention (ADR-0036)</div>
              <div className="kv-card">
                <div className="kv-row">
                  <span>Presence Role</span>
                  <span
                    className={`micro-tag ${
                      role === 'attention' ? 'amber' : role === 'present' ? 'amber' : ''
                    }`}
                  >
                    {role === 'attention'
                      ? 'ATTENDING ROUTER (IMPLICIT)'
                      : role === 'present'
                        ? 'EXPLICITLY PRESENT'
                        : 'ABSENT · AUTONOMOUS'}
                  </span>
                </div>
                <div className="kv-row">
                  <span>Hosted On</span>
                  <button
                    type="button"
                    className="mini-pill-btn"
                    onClick={() => onSelect({ kind: 'runtime', id: runtime.id })}
                  >
                    {runtime.label}
                  </button>
                </div>
                <div className="kv-row">
                  <span>Held Messages</span>
                  <code>{coglet.heldMessages.length} / 64</code>
                </div>
              </div>

              <div className="action-btn-grid">
                {role !== 'attention' && (
                  <button
                    type="button"
                    className="action-btn amber"
                    onClick={() => onTogglePresence(coglet.id)}
                  >
                    <Eye size={13} />
                    {role === 'present' ? 'Leave Presence' : 'Make Present'}
                  </button>
                )}
                {coglet.kind === 'router' && role !== 'attention' && (
                  <button
                    type="button"
                    className="action-btn amber"
                    onClick={() => onSetAttention(coglet.id)}
                  >
                    <Radio size={13} />
                    Set Attention Here
                  </button>
                )}
                {role === 'absent' && (
                  <button
                    type="button"
                    className="action-btn"
                    onClick={() => onRequestPresence(coglet.id)}
                  >
                    <BellRing size={13} />
                    Request Attention
                  </button>
                )}
                {coglet.heldMessages.length > 0 && (
                  <button
                    type="button"
                    className="action-btn cyan"
                    onClick={() => onFlushCheckIn(coglet.id)}
                  >
                    <Send size={13} />
                    Flush Check-In ({coglet.heldMessages.length})
                  </button>
                )}
              </div>
            </div>

            <div className="inspector-section">
              <div className="inspector-label">Execution & Unforged Identity</div>
              <div className="kv-card">
                <div className="kv-row">
                  <span>Engine</span>
                  <code>{coglet.engine} (fuel-metered)</code>
                </div>
                <div className="kv-row">
                  <span>Status</span>
                  <span className={`micro-tag ${coglet.status === 'running' ? 'mint' : 'amber'}`}>
                    {coglet.status.toUpperCase()}
                  </span>
                </div>
                <div className="kv-row">
                  <span>Latest Step</span>
                  <code>#{coglet.step} ({coglet.usage.lastStepMs}ms)</code>
                </div>
                <div className="kv-row">
                  <span>State Tree Hash</span>
                  <code style={{ color: '#B898F8' }}>{coglet.treeHash}</code>
                </div>
                <div className="kv-row">
                  <span>Policy Ref</span>
                  <code style={{ color: '#63D2F5' }}>{coglet.policyHash}</code>
                </div>
                <div className="kv-row">
                  <span>Compute / Mem</span>
                  <code>
                    {coglet.usage.computePct}% · {coglet.usage.memoryMb} / {coglet.manifest.budgets.memoryMb} MB
                  </code>
                </div>
              </div>
            </div>

            <div className="inspector-section">
              <div className="inspector-label">Manifest Capabilities</div>
              <div className="kv-card">
                <div style={{ fontSize: 11, color: 'var(--ink-muted)' }}>subscribes</div>
                <div className="device-stage-tags">
                  {coglet.manifest.subscribes.length ? (
                    coglet.manifest.subscribes.map((op) => (
                      <span key={op} className="micro-tag mint">
                        {op}
                      </span>
                    ))
                  ) : (
                    <span className="micro-tag">(inbox & service calls only)</span>
                  )}
                </div>
                <div style={{ fontSize: 11, color: 'var(--ink-muted)', marginTop: 4 }}>needs</div>
                <div className="device-stage-tags">
                  {coglet.manifest.needs.map((op) => (
                    <span key={op} className="micro-tag cyan">
                      {op}
                    </span>
                  ))}
                </div>
                {coglet.manifest.owns.length > 0 && (
                  <>
                    <div style={{ fontSize: 11, color: 'var(--ink-muted)', marginTop: 4 }}>
                      owns (exclusive)
                    </div>
                    <div className="device-stage-tags">
                      {coglet.manifest.owns.map((op) => (
                        <span key={op} className="micro-tag amber">
                          {op}
                        </span>
                      ))}
                    </div>
                  </>
                )}
              </div>
            </div>

            {grantedAdapters.length > 0 && (
              <div className="inspector-section">
                <div className="inspector-label">Mounted /net/ Adapter Grants</div>
                {grantedAdapters.map((adp) => (
                  <div key={adp.id} className="kv-card">
                    <div className="kv-row">
                      <code style={{ color: '#63D2F5' }}>{adp.mountPath}</code>
                      <button
                        type="button"
                        className="mini-pill-btn"
                        onClick={() => onSelect({ kind: 'adapter', id: adp.id })}
                      >
                        {adp.label}
                      </button>
                    </div>
                    <div className="device-stage-tags">
                      {adp.grantedCoglets[coglet.id].map((g) => (
                        <span key={g} className="micro-tag mint">
                          {g}
                        </span>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </>
        )}

        {tab === 'fs' && (
          <>
            <div className="inspector-section">
              <div className="inspector-label">Virtual Tree (refs/coglets/{coglet.id}/state)</div>
              <div className="file-list">
                {fileEntries.map((f) => {
                  const touchedNow = f.modifiedAtStep === state.stepIndex && state.stepIndex > 0;
                  return (
                    <button
                      key={f.path}
                      type="button"
                      className={`file-row ${activeFile?.path === f.path ? 'active' : ''}`}
                      onClick={() => setSelectedPath(f.path)}
                    >
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                        <FileCode2 size={12} />/{f.path}
                      </span>
                      <span style={{ display: 'inline-flex', gap: 4 }}>
                        {f.isNew && touchedNow && <span className="micro-tag mint">NEW</span>}
                        {!f.isNew && touchedNow && <span className="micro-tag cyan">MOD</span>}
                        {f.hostOwned && <span className="micro-tag">RO</span>}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>

            {activeFile && (
              <div className="inspector-section">
                <div className="inspector-label">
                  /{activeFile.path} · {activeFile.sizeBytes} bytes
                </div>
                <pre className="code-block">{activeFile.content}</pre>
              </div>
            )}
          </>
        )}

        {tab === 'commits' && (
          <div className="inspector-section">
            <div className="inspector-label">
              Deterministic Step Journal (stateₙ ⊕ inputₙ → stateₙ₊₁)
            </div>
            {coglet.commits.map((cm) => (
              <div key={cm.step} className="commit-card">
                <div className="commit-card-top">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                    <GitCommitHorizontal size={13} style={{ color: '#87EFBC' }} />
                    <strong>step #{cm.step}</strong>
                  </span>
                  <span className="commit-hash">{cm.treeHash.slice(0, 10)}</span>
                </div>
                <div className="commit-input">{cm.inputSummary}</div>
                <div className="kv-row" style={{ fontSize: 10 }}>
                  <span>
                    parent {cm.parentHash.slice(0, 8)} · t={cm.logicalTime}
                  </span>
                  <span className="micro-tag mint">
                    {cm.status} · {cm.durationMs}ms
                  </span>
                </div>
                {cm.stagedEffects.length > 0 && (
                  <div className="commit-effects">
                    {cm.stagedEffects.map((eff) => (
                      <span key={eff} className="micro-tag cyan">
                        → {eff}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}

        {tab === 'manage' && (
          <>
            <div className="inspector-section">
              <div className="inspector-label">Runtime-Served Manage Port Controls</div>
              <div className="action-btn-grid">
                <button
                  type="button"
                  className="action-btn"
                  onClick={() => onTogglePauseCoglet(coglet.id)}
                >
                  {coglet.status === 'paused' ? <Play size={13} /> : <Pause size={13} />}
                  {coglet.status === 'paused' ? 'Resume Loop' : 'Pause Boundary'}
                </button>
                <button
                  type="button"
                  className="action-btn"
                  onClick={() => onStepCogletOnce(coglet.id)}
                >
                  <StepForward size={13} />
                  Debug Step +1
                </button>
                <button
                  type="button"
                  className="action-btn cyan"
                  style={{ gridColumn: '1 / -1' }}
                  onClick={() => onPushPatch(coglet.id)}
                >
                  <Sparkles size={13} />
                  Merge Signed Candidate Patch → policy ref
                </button>
              </div>
            </div>

            <div className="inspector-section">
              <div className="inspector-label">Policy Patch History ({coglet.patches.length})</div>
              {coglet.patches.length === 0 ? (
                <div className="kv-card" style={{ color: 'var(--ink-muted)', fontSize: 11.5 }}>
                  No patches applied since initial deployment ({coglet.policyHash}).
                </div>
              ) : (
                coglet.patches.map((p) => (
                  <div key={p.generation} className="commit-card">
                    <div className="commit-card-top">
                      <strong style={{ color: '#63D2F5' }}>gen {p.generation} · {p.revision}</strong>
                      <span style={{ color: 'var(--ink-muted)' }}>{p.timestamp}</span>
                    </div>
                    <div className="commit-input">{p.summary}</div>
                    <div className="kv-row" style={{ fontSize: 10 }}>
                      <span>by {p.appliedBy}</span>
                      <span>{p.ticketId ?? 'direct'}</span>
                    </div>
                  </div>
                ))
              )}
            </div>

            <div className="inspector-section">
              <div className="inspector-label">tail_log() Stream</div>
              <pre className="code-block">
                {coglet.logs
                  .map((l) => `[${l.time}] ${l.level.toUpperCase()} ${l.message}`)
                  .join('\n')}
              </pre>
            </div>
          </>
        )}
      </div>
    </>
  );
}

export function InspectorDrawer(props: InspectorDrawerProps) {
  const { state, selection, busOpen, onClose, onSelect } = props;
  if (!selection) return null;
  const drawerClass = `inspector-drawer ${busOpen ? 'bus-open' : ''}`;

  if (selection.kind === 'coglet') {
    const coglet = state.coglets[selection.id];
    if (!coglet) return null;
    return (
      <aside className={drawerClass} aria-label="Coglet Inspector">
        <div className="inspector-head">
          <div className="inspector-head-title">
            <div className="inspector-eyebrow">COGLET · {coglet.kind.toUpperCase()}</div>
            <h2 className="inspector-h2">{coglet.label}</h2>
            <div className="inspector-role">{coglet.role}</div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Close inspector">
            <X size={15} />
          </button>
        </div>
        <CogletInspector coglet={coglet} {...props} />
      </aside>
    );
  }

  if (selection.kind === 'runtime') {
    const rt = state.runtimes[selection.id];
    if (!rt) return null;
    return (
      <aside className={drawerClass} aria-label="Runtime Inspector">
        <div className="inspector-head">
          <div className="inspector-head-title">
            <div className="inspector-eyebrow">RUNTIME · {rt.location}</div>
            <h2 className="inspector-h2">{rt.label}</h2>
            <div className="inspector-role">{rt.subtitle}</div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Close inspector">
            <X size={15} />
          </button>
        </div>
        <div className="inspector-body">
          <div className="inspector-section">
            <div className="inspector-label">Runtime Profile</div>
            <div className="kv-card">
              <div className="kv-row">
                <span>Runner</span>
                <code>{rt.runner}</code>
              </div>
              <div className="kv-row">
                <span>Peer Mesh</span>
                <span className={`micro-tag ${rt.status === 'online' ? 'mint' : 'orange'}`}>
                  {rt.status.toUpperCase()}
                </span>
              </div>
              <div className="kv-row">
                <span>Local Hub</span>
                <code>
                  {rt.hubRouterId} + {rt.hubOptimizerId}
                </code>
              </div>
              <div className="kv-row">
                <span>Unforged Namespace</span>
                <code style={{ color: '#B898F8' }}>{rt.unforgedNamespace}</code>
              </div>
            </div>
            <button
              type="button"
              className="action-btn"
              onClick={() => props.onTogglePartition(rt.id)}
            >
              <WifiOff size={13} />
              {rt.status === 'partitioned'
                ? 'Heal Peer Mesh Partition'
                : 'Simulate Network Partition'}
            </button>
          </div>

          <div className="inspector-section">
            <div className="inspector-label">Mounted /net/ Adapters ({rt.adapterIds.length})</div>
            {rt.adapterIds.map((id) => {
              const adp = state.adapters[id];
              return (
                <button
                  key={id}
                  type="button"
                  className="adapter-card"
                  onClick={() => onSelect({ kind: 'adapter', id })}
                >
                  <div className="adapter-mount">{adp.mountPath}</div>
                  <div className="adapter-name">{adp.label}</div>
                </button>
              );
            })}
          </div>

          <div className="inspector-section">
            <div className="inspector-label">Hosted Coglets ({rt.cogletIds.length})</div>
            <div className="file-list">
              {rt.cogletIds.map((cid) => {
                const c = state.coglets[cid];
                const r = getCogletPresenceRole(state, cid);
                return (
                  <button
                    key={cid}
                    type="button"
                    className="file-row"
                    onClick={() => onSelect({ kind: 'coglet', id: cid })}
                  >
                    <span>{c.label}</span>
                    <span className={`micro-tag ${r !== 'absent' ? 'amber' : ''}`}>
                      {r === 'attention' ? 'ATTN' : r === 'present' ? 'PRESENT' : `#${c.step}`}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>
        </div>
      </aside>
    );
  }

  if (selection.kind === 'adapter') {
    const adp = state.adapters[selection.id];
    if (!adp) return null;
    return (
      <aside className={drawerClass} aria-label="Adapter Inspector">
        <div className="inspector-head">
          <div className="inspector-head-title">
            <div className="inspector-eyebrow">MOUNTED ADAPTER · {adp.mountPath}</div>
            <h2 className="inspector-h2">{adp.label}</h2>
            <div className="inspector-role">{adp.summary}</div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Close inspector">
            <X size={15} />
          </button>
        </div>
        <div className="inspector-body">
          <div className="inspector-section">
            <div className="inspector-label">Capability Surface (App Boundary)</div>
            <div className="kv-card">
              <div style={{ fontSize: 11, color: 'var(--ink-muted)' }}>Events emitted</div>
              <div className="device-stage-tags">
                {adp.events.map((ev) => (
                  <span key={ev} className="micro-tag mint">
                    {ev}
                  </span>
                ))}
              </div>
              <div style={{ fontSize: 11, color: 'var(--ink-muted)', marginTop: 4 }}>Reads</div>
              <div className="device-stage-tags">
                {adp.reads.map((rd) => (
                  <span key={rd} className="micro-tag violet">
                    {rd}
                  </span>
                ))}
              </div>
              <div style={{ fontSize: 11, color: 'var(--ink-muted)', marginTop: 4 }}>Actions</div>
              <div className="device-stage-tags">
                {adp.actions.map((ac) => (
                  <span key={ac} className="micro-tag cyan">
                    {ac}
                  </span>
                ))}
              </div>
            </div>
          </div>

          <div className="inspector-section">
            <div className="inspector-label">
              Active Grants (Only the Adapter Can Grant)
            </div>
            {Object.entries(adp.grantedCoglets).map(([cid, ops]) => (
              <div key={cid} className="kv-card">
                <div className="kv-row">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, color: 'var(--ink-primary)' }}>
                    <ShieldCheck size={13} style={{ color: '#87EFBC' }} />
                    {state.coglets[cid]?.label ?? cid}
                  </span>
                  <button
                    type="button"
                    className="mini-pill-btn"
                    onClick={() => onSelect({ kind: 'coglet', id: cid })}
                  >
                    Inspect
                  </button>
                </div>
                <div className="device-stage-tags">
                  {ops.map((o) => (
                    <span key={o} className="micro-tag">
                      {o}
                    </span>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </div>
      </aside>
    );
  }

  // Presence Manager Drawer (ADR-0036)
  if (!state.presence.known) {
    return (
      <aside className={drawerClass} aria-label="Presence Manager">
        <div className="inspector-head">
          <div className="inspector-head-title">
            <div className="inspector-eyebrow">ADR-0036 · PRESENCE UNKNOWN</div>
            <h2 className="inspector-h2">Not Recorded in Trace Export</h2>
            <div className="inspector-role">
              Standalone ABI trace exports record per-coglet steps, git-tree hashes, and /data files,
              not live router presence snapshots. Cogservatory never fabricates unknown presence.
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Close inspector">
            <X size={15} />
          </button>
        </div>
      </aside>
    );
  }

  const routers = Object.values(state.coglets).filter((c) => c.kind === 'router');
  const nonRouters = Object.values(state.coglets).filter((c) => c.kind !== 'router');

  return (
    <aside className={drawerClass} aria-label="Presence Manager">
      <div className="inspector-head">
        <div className="inspector-head-title">
          <div className="inspector-eyebrow">ADR-0036 · PRESENCE & ATTENTION</div>
          <h2 className="inspector-h2">
            {state.presence.cogentName} ({state.presence.present.length}/{state.presence.limit})
          </h2>
          <div className="inspector-role">
            Presence is attention, not authority. Absent coglets keep running autonomously and
            deliver unsolicited reports in check-ins.
          </div>
        </div>
        <button type="button" className="icon-btn" onClick={onClose} aria-label="Close inspector">
          <X size={15} />
        </button>
      </div>
      <div className="inspector-body">
        <div className="inspector-section">
          <div className="inspector-label">
            Attending Router (Implicitly Present · Excluded from Limit)
          </div>
          <div className="file-list">
            {routers.map((r) => {
              const isAttn = state.presence.attention === r.id;
              return (
                <button
                  key={r.id}
                  type="button"
                  className={`file-row ${isAttn ? 'active' : ''}`}
                  onClick={() => props.onSetAttention(r.id)}
                >
                  <span>
                    {r.label} ({r.runtimeId})
                  </span>
                  {isAttn ? (
                    <span className="micro-tag amber">ATTENDING</span>
                  ) : (
                    <span className="micro-tag">Move here</span>
                  )}
                </button>
              );
            })}
          </div>
        </div>

        <div className="inspector-section">
          <div className="inspector-label">
            Toggle Explicit Presence (Revision #{state.presence.revision})
          </div>
          <div className="file-list">
            {nonRouters.map((c) => {
              const isPres = state.presence.present.includes(c.id);
              return (
                <button
                  key={c.id}
                  type="button"
                  className={`file-row ${isPres ? 'active' : ''}`}
                  onClick={() => props.onTogglePresence(c.id)}
                >
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    {isPres && <CheckCircle2 size={12} style={{ color: '#F5B77E' }} />}
                    {c.label} · {c.runtimeId}
                  </span>
                  <span style={{ display: 'inline-flex', gap: 5 }}>
                    {c.heldMessages.length > 0 && (
                      <span className="chip-held">{c.heldMessages.length} held</span>
                    )}
                    <span className={`micro-tag ${isPres ? 'amber' : ''}`}>
                      {isPres ? 'PRESENT' : 'ABSENT'}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        </div>

        <button
          type="button"
          className="action-btn cyan"
          onClick={() => props.onFlushCheckIn()}
        >
          <Send size={13} />
          Flush All Absent Router Check-Ins
        </button>
      </div>
    </aside>
  );
}
