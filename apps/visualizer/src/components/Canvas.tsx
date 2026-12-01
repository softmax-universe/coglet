import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { MessageEvent, ObservatoryState, SelectionTarget } from '../model/types';
import type { ContextMenuState } from './ContextMenu';
import { RuntimeCard } from './RuntimeCard';

interface CanvasProps {
  state: ObservatoryState;
  zoom: number;
  pan: { x: number; y: number };
  expandedRuntimes: Record<string, boolean>;
  autoXrayByZoom: boolean;
  selection: SelectionTarget;
  presenceOverlayOn: boolean;
  busOpen: boolean;
  highlightedCorrelationId: string | null;
  onPanZoomChange: (next: { zoom: number; pan: { x: number; y: number } }) => void;
  onMoveRuntime: (runtimeId: string, pos: { x: number; y: number }) => void;
  onToggleExpand: (runtimeId: string) => void;
  onSelect: (target: SelectionTarget) => void;
  onInspect: (target: SelectionTarget) => void;
  onContextMenu: (menu: ContextMenuState) => void;
  onClearInteraction: () => void;
  onTogglePresence: (cogletId: string) => void;
  onTogglePartition: (runtimeId: string) => void;
}

function getRuntimeCenter(
  rt: { position: { x: number; y: number } },
  expanded: boolean,
): { x: number; y: number } {
  return {
    x: rt.position.x + (expanded ? 325 : 186),
    y: rt.position.y + (expanded ? 175 : 118),
  };
}

function makeCurve(a: { x: number; y: number }, b: { x: number; y: number }) {
  const mx = (a.x + b.x) / 2;
  const my = (a.y + b.y) / 2;
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len = Math.hypot(dx, dy) || 1;
  const bend = Math.min(48, len * 0.12);
  const cx = mx - (dy / len) * bend;
  const cy = my + (dx / len) * bend;
  return {
    d: `M ${a.x} ${a.y} Q ${cx} ${cy} ${b.x} ${b.y}`,
    midX: 0.25 * a.x + 0.5 * cx + 0.25 * b.x,
    midY: 0.25 * a.y + 0.5 * cy + 0.25 * b.y,
  };
}

export function Canvas({
  state,
  zoom,
  pan,
  expandedRuntimes,
  autoXrayByZoom,
  selection,
  presenceOverlayOn,
  busOpen,
  highlightedCorrelationId,
  onPanZoomChange,
  onMoveRuntime,
  onToggleExpand,
  onSelect,
  onInspect,
  onContextMenu,
  onClearInteraction,
  onTogglePresence,
  onTogglePartition,
}: CanvasProps) {
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [draggingRuntime, setDraggingRuntime] = useState<string | null>(null);

  const isExpanded = useCallback(
    (runtimeId: string) => Boolean(expandedRuntimes[runtimeId] ?? autoXrayByZoom),
    [expandedRuntimes, autoXrayByZoom],
  );

  // Active messages for animation & correlation highlights
  const activeMessages = useMemo(() => {
    const idSet = new Set(state.activeMessageIds);
    return state.messages.filter(
      (m) => idSet.has(m.id) || (highlightedCorrelationId && m.correlationId === highlightedCorrelationId),
    );
  }, [state.messages, state.activeMessageIds, highlightedCorrelationId]);

  const handleWheel = useCallback(
    (e: WheelEvent) => {
      e.preventDefault();
      const vp = viewportRef.current;
      if (!vp) return;
      const rect = vp.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      const factor = Math.exp(-e.deltaY * 0.0012);
      const nextZoom = Math.max(0.42, Math.min(1.85, zoom * factor));
      const ratio = nextZoom / zoom;
      onPanZoomChange({
        zoom: nextZoom,
        pan: {
          x: mx - (mx - pan.x) * ratio,
          y: my - (my - pan.y) * ratio,
        },
      });
    },
    [zoom, pan, onPanZoomChange],
  );

  useEffect(() => {
    const vp = viewportRef.current;
    if (!vp) return;
    vp.addEventListener('wheel', handleWheel, { passive: false });
    return () => vp.removeEventListener('wheel', handleWheel);
  }, [handleWheel]);

  const handleViewportPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest('.runtime-card')) return;
    const startX = e.clientX;
    const startY = e.clientY;
    const originPan = { ...pan };
    let moved = false;
    e.currentTarget.setPointerCapture(e.pointerId);

    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - startX;
      const dy = ev.clientY - startY;
      if (Math.hypot(dx, dy) > 3) moved = true;
      onPanZoomChange({
        zoom,
        pan: { x: originPan.x + dx, y: originPan.y + dy },
      });
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      if (!moved) onClearInteraction();
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

  const handleStartDragRuntime = (runtimeId: string, e: React.PointerEvent) => {
    e.stopPropagation();
    if (e.button !== 0) return;
    const rt = state.runtimes[runtimeId];
    if (!rt) return;
    const startX = e.clientX;
    const startY = e.clientY;
    const orig = { ...rt.position };
    let hasMoved = false;

    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - startX;
      const dy = ev.clientY - startY;
      if (!hasMoved && Math.hypot(dx, dy) < 4) return;
      if (!hasMoved) {
        hasMoved = true;
        setDraggingRuntime(runtimeId);
      }
      onMoveRuntime(runtimeId, {
        x: Math.round(orig.x + dx / zoom),
        y: Math.round(orig.y + dy / zoom),
      });
    };
    const onUp = () => {
      setDraggingRuntime(null);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

  // Deduplicate cross-runtime active packets for floating badges
  const packetBadges = useMemo(() => {
    const out: Array<{ msg: MessageEvent; x: number; y: number }> = [];
    const seenPairs = new Map<string, number>();
    for (const msg of activeMessages.slice(0, 4)) {
      const srcRt = state.runtimes[msg.fromRuntime];
      const dstRt = state.runtimes[msg.toRuntime];
      if (!srcRt || !dstRt) continue;
      if (srcRt.id === dstRt.id) {
        const c = getRuntimeCenter(srcRt, isExpanded(srcRt.id));
        const key = `${srcRt.id}:local`;
        const idx = seenPairs.get(key) ?? 0;
        seenPairs.set(key, idx + 1);
        out.push({ msg, x: c.x, y: srcRt.position.y - 20 - idx * 28 });
      } else {
        const a = getRuntimeCenter(srcRt, isExpanded(srcRt.id));
        const b = getRuntimeCenter(dstRt, isExpanded(dstRt.id));
        const { midX, midY } = makeCurve(a, b);
        const key = [srcRt.id, dstRt.id].sort().join(':');
        const idx = seenPairs.get(key) ?? 0;
        seenPairs.set(key, idx + 1);
        out.push({ msg, x: midX, y: midY + idx * 28 - 8 });
      }
    }
    return out;
  }, [activeMessages, state.runtimes, isExpanded]);

  const gridSize = Math.max(14, 28 * zoom);

  return (
    <main
      ref={viewportRef}
      className="obs-viewport"
      aria-label="Distributed Cogent Spatial Canvas"
      onPointerDown={handleViewportPointerDown}
      style={{ cursor: draggingRuntime ? 'grabbing' : undefined }}
    >
      <div
        className="obs-grid-bg"
        style={{
          backgroundSize: `${gridSize}px ${gridSize}px`,
          backgroundPosition: `${pan.x}px ${pan.y}px`,
        }}
      />

      <div
        className="obs-plane"
        style={{
          transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})`,
        }}
      >
        {/* Peered Router Mesh Conduits */}
        <svg className="mesh-svg" aria-hidden="true">
          {state.peerLinks.map((link) => {
            const src = state.runtimes[link.source];
            const dst = state.runtimes[link.target];
            if (!src || !dst) return null;
            const a = getRuntimeCenter(src, isExpanded(src.id));
            const b = getRuntimeCenter(dst, isExpanded(dst.id));
            const { d, midX, midY } = makeCurve(a, b);
            const isPartitioned = src.status === 'partitioned' || dst.status === 'partitioned';

            const matchingMsg = activeMessages.find(
              (m) =>
                (m.fromRuntime === link.source && m.toRuntime === link.target) ||
                (m.fromRuntime === link.target && m.toRuntime === link.source),
            );

            return (
              <g key={link.id}>
                <path
                  d={d}
                  className={[
                    'peer-edge-base',
                    isPartitioned ? 'partitioned' : '',
                    matchingMsg ? 'highlighted' : '',
                  ]
                    .filter(Boolean)
                    .join(' ')}
                />
                {!isPartitioned && matchingMsg && (
                  <path
                    d={d}
                    className={`peer-edge-pulse channel-${matchingMsg.channel}`}
                  />
                )}
                <text
                  x={midX}
                  y={midY + 14}
                  textAnchor="middle"
                  className="peer-latency-pill"
                >
                  {isPartitioned ? 'partitioned' : `${link.latencyMs}ms · iroh`}
                </text>
              </g>
            );
          })}
        </svg>

        {/* Active Message Badges */}
        {packetBadges.map(({ msg, x, y }) => (
          <div
            key={msg.id}
            className={`packet-badge channel-${msg.channel}`}
            style={{ left: x, top: y }}
          >
            <span>●</span>
            <span>{msg.opName}</span>
            {msg.deliveryState === 'held' && (
              <span style={{ opacity: 0.85, fontSize: 9.5 }}>[HELD]</span>
            )}
          </div>
        ))}

        {/* Distributed Runtime Cards */}
        {Object.values(state.runtimes).map((runtime) => (
          <RuntimeCard
            key={runtime.id}
            runtime={runtime}
            state={state}
            expanded={isExpanded(runtime.id)}
            selection={selection}
            presenceOverlayOn={presenceOverlayOn}
            onToggleExpand={onToggleExpand}
            onSelect={onSelect}
            onInspect={onInspect}
            onContextMenu={onContextMenu}
            onTogglePresence={onTogglePresence}
            onTogglePartition={onTogglePartition}
            onStartDrag={handleStartDragRuntime}
          />
        ))}
      </div>

      {/* Subtle Floating Legend */}
      {!busOpen && (
        <div className="canvas-legend">
          <span className="legend-item">
            <span className="legend-swatch" style={{ background: '#F5B77E' }} />
            Presence
          </span>
          <span className="legend-item">
            <span className="legend-swatch" style={{ background: '#87EFBC' }} />
            Front-End
          </span>
          <span className="legend-item">
            <span className="legend-swatch" style={{ background: '#63D2F5' }} />
            Manage Port
          </span>
          <span className="legend-item">
            <span className="legend-swatch" style={{ background: '#FF8F6B' }} />
            Optimizer
          </span>
          <span style={{ color: 'var(--ink-muted)', marginLeft: 4 }}>
            · Drag to move · Dbl-click inspect · Right-click menu
          </span>
        </div>
      )}
    </main>
  );
}
