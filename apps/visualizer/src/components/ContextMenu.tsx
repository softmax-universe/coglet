import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  BellRing,
  Eye,
  FileCode2,
  GitCommitHorizontal,
  Inspect,
  Layers,
  Maximize2,
  Minimize2,
  Pause,
  Play,
  Radio,
  Send,
  ShieldCheck,
  Sparkles,
  StepForward,
  Terminal,
  WifiOff,
} from 'lucide-react';
import { getCogletPresenceRole } from '../model/engine';
import type { ObservatoryState, SelectionTarget } from '../model/types';

export type CogletInspectorTab = 'anatomy' | 'fs' | 'commits' | 'manage';

export interface ContextMenuState {
  x: number;
  y: number;
  target: Exclude<SelectionTarget, null | { kind: 'presence' }>;
}

interface ContextMenuProps {
  menu: ContextMenuState | null;
  state: ObservatoryState;
  expandedRuntimes: Record<string, boolean>;
  onClose: () => void;
  onInspect: (target: SelectionTarget, tab?: CogletInspectorTab) => void;
  onToggleExpand: (runtimeId: string) => void;
  onFocusRuntime: (runtimeId: string) => void;
  onTogglePartition: (runtimeId: string) => void;
  onTogglePresence: (cogletId: string) => void;
  onSetAttention: (routerCogletId: string) => void;
  onRequestPresence: (cogletId: string) => void;
  onFlushCheckIn: (cogletId?: string) => void;
  onTogglePauseCoglet: (cogletId: string) => void;
  onStepCogletOnce: (cogletId: string) => void;
  onPushPatch: (cogletId: string) => void;
}

export function ContextMenu({
  menu,
  state,
  expandedRuntimes,
  onClose,
  onInspect,
  onToggleExpand,
  onFocusRuntime,
  onTogglePartition,
  onTogglePresence,
  onSetAttention,
  onRequestPresence,
  onFlushCheckIn,
  onTogglePauseCoglet,
  onStepCogletOnce,
  onPushPatch,
}: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: 0, top: 0 });

  useLayoutEffect(() => {
    if (!menu) return;
    const el = menuRef.current;
    const w = el?.offsetWidth ?? 248;
    const h = el?.offsetHeight ?? 280;
    const pad = 12;
    const left = Math.max(pad, Math.min(window.innerWidth - w - pad, menu.x));
    const top = Math.max(pad, Math.min(window.innerHeight - h - pad, menu.y));
    setPos({ left, top });
  }, [menu]);

  useEffect(() => {
    if (!menu) return;
    const handlePointerDown = (e: PointerEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('pointerdown', handlePointerDown, true);
    window.addEventListener('keydown', handleKey);
    return () => {
      window.removeEventListener('pointerdown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKey);
    };
  }, [menu, onClose]);

  if (!menu) return null;

  const run = (fn: () => void) => {
    fn();
    onClose();
  };

  if (menu.target.kind === 'runtime') {
    const rt = state.runtimes[menu.target.id];
    if (!rt) return null;
    const isExp = Boolean(expandedRuntimes[rt.id]);
    const isPart = rt.status === 'partitioned';
    return (
      <div
        ref={menuRef}
        className="context-menu"
        style={{ left: pos.left, top: pos.top }}
        role="menu"
        aria-label={`${rt.label} actions`}
      >
        <div className="context-menu-header">
          <span className="context-menu-eyebrow">RUNTIME · {rt.location}</span>
          <strong>{rt.label}</strong>
        </div>
        <button
          type="button"
          className="context-menu-item"
          role="menuitem"
          onClick={() => run(() => onInspect({ kind: 'runtime', id: rt.id }))}
        >
          <Inspect size={13} />
          <span>Inspect Runtime</span>
          <kbd>Dbl-click</kbd>
        </button>
        <button
          type="button"
          className="context-menu-item"
          role="menuitem"
          onClick={() => run(() => onToggleExpand(rt.id))}
        >
          {isExp ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
          <span>{isExp ? 'Collapse to Macro' : 'Expand X-Ray Internals'}</span>
        </button>
        <button
          type="button"
          className="context-menu-item"
          role="menuitem"
          onClick={() => run(() => onFocusRuntime(rt.id))}
        >
          <Layers size={13} />
          <span>Focus & Zoom Here</span>
        </button>
        <div className="context-menu-sep" />
        <button
          type="button"
          className={`context-menu-item ${isPart ? 'accent-mint' : 'accent-rose'}`}
          role="menuitem"
          onClick={() => run(() => onTogglePartition(rt.id))}
        >
          <WifiOff size={13} />
          <span>{isPart ? 'Heal Peer Mesh Links' : 'Simulate Network Partition'}</span>
        </button>
      </div>
    );
  }

  if (menu.target.kind === 'adapter') {
    const adp = state.adapters[menu.target.id];
    if (!adp) return null;
    return (
      <div
        ref={menuRef}
        className="context-menu"
        style={{ left: pos.left, top: pos.top }}
        role="menu"
        aria-label={`${adp.label} actions`}
      >
        <div className="context-menu-header">
          <span className="context-menu-eyebrow">ADAPTER · {adp.mountPath}</span>
          <strong>{adp.label}</strong>
        </div>
        <button
          type="button"
          className="context-menu-item"
          role="menuitem"
          onClick={() => run(() => onInspect({ kind: 'adapter', id: adp.id }))}
        >
          <ShieldCheck size={13} />
          <span>Inspect Capabilities & Grants</span>
          <kbd>Dbl-click</kbd>
        </button>
        <button
          type="button"
          className="context-menu-item"
          role="menuitem"
          onClick={() => run(() => onInspect({ kind: 'runtime', id: adp.runtimeId }))}
        >
          <Inspect size={13} />
          <span>Inspect Host Runtime</span>
        </button>
      </div>
    );
  }

  const coglet = state.coglets[menu.target.id];
  if (!coglet) return null;
  const role = getCogletPresenceRole(state, coglet.id);

  return (
    <div
      ref={menuRef}
      className="context-menu"
      style={{ left: pos.left, top: pos.top }}
      role="menu"
      aria-label={`${coglet.label} actions`}
    >
      <div className="context-menu-header">
        <span className="context-menu-eyebrow">
          COGLET · {coglet.kind.toUpperCase()} · #{coglet.step}
        </span>
        <strong>{coglet.label}</strong>
      </div>

      <button
        type="button"
        className="context-menu-item"
        role="menuitem"
        onClick={() => run(() => onInspect({ kind: 'coglet', id: coglet.id }, 'anatomy'))}
      >
        <Inspect size={13} />
        <span>Inspect Anatomy & Manifest</span>
        <kbd>Dbl-click</kbd>
      </button>
      <button
        type="button"
        className="context-menu-item"
        role="menuitem"
        onClick={() => run(() => onInspect({ kind: 'coglet', id: coglet.id }, 'fs'))}
      >
        <FileCode2 size={13} />
        <span>Browse Files (/code /data /logs)</span>
      </button>
      <button
        type="button"
        className="context-menu-item"
        role="menuitem"
        onClick={() => run(() => onInspect({ kind: 'coglet', id: coglet.id }, 'commits'))}
      >
        <GitCommitHorizontal size={13} />
        <span>View Step Commit Graph</span>
      </button>
      <button
        type="button"
        className="context-menu-item"
        role="menuitem"
        onClick={() => run(() => onInspect({ kind: 'coglet', id: coglet.id }, 'manage'))}
      >
        <Terminal size={13} />
        <span>Open Manage Port & Logs</span>
      </button>

      <div className="context-menu-sep" />

      {role !== 'attention' && (
        <button
          type="button"
          className="context-menu-item accent-amber"
          role="menuitem"
          onClick={() => run(() => onTogglePresence(coglet.id))}
        >
          <Eye size={13} />
          <span>{role === 'present' ? 'Leave Presence (Autonomous)' : 'Make Present (ADR-0036)'}</span>
        </button>
      )}
      {coglet.kind === 'router' && role !== 'attention' && (
        <button
          type="button"
          className="context-menu-item accent-amber"
          role="menuitem"
          onClick={() => run(() => onSetAttention(coglet.id))}
        >
          <Radio size={13} />
          <span>Set Attention Router Here</span>
        </button>
      )}
      {role === 'absent' && (
        <button
          type="button"
          className="context-menu-item"
          role="menuitem"
          onClick={() => run(() => onRequestPresence(coglet.id))}
        >
          <BellRing size={13} />
          <span>Emit presence.request</span>
        </button>
      )}
      {coglet.heldMessages.length > 0 && (
        <button
          type="button"
          className="context-menu-item accent-cyan"
          role="menuitem"
          onClick={() => run(() => onFlushCheckIn(coglet.id))}
        >
          <Send size={13} />
          <span>Flush Check-In ({coglet.heldMessages.length} held)</span>
        </button>
      )}

      <div className="context-menu-sep" />

      <button
        type="button"
        className="context-menu-item"
        role="menuitem"
        onClick={() => run(() => onTogglePauseCoglet(coglet.id))}
      >
        {coglet.status === 'paused' ? <Play size={13} /> : <Pause size={13} />}
        <span>{coglet.status === 'paused' ? 'Resume Event Loop' : 'Pause at Step Boundary'}</span>
      </button>
      <button
        type="button"
        className="context-menu-item"
        role="menuitem"
        onClick={() => run(() => onStepCogletOnce(coglet.id))}
      >
        <StepForward size={13} />
        <span>Debug Step +1</span>
      </button>
      <button
        type="button"
        className="context-menu-item accent-cyan"
        role="menuitem"
        onClick={() => run(() => onPushPatch(coglet.id))}
      >
        <Sparkles size={13} />
        <span>Merge Signed Policy Patch</span>
      </button>
    </div>
  );
}
