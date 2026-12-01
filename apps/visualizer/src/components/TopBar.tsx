import {
  ChevronDown,
  Eye,
  EyeOff,
  Layers,
  Maximize,
  Minus,
  Plus,
  Radio,
  Search,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import type { ObservatoryState } from '../model/types';
import { SoftmaxFaceSvg } from './DeviceVisuals';

interface TopBarProps {
  state: ObservatoryState;
  zoom: number;
  anyExpanded: boolean;
  presenceOverlayOn: boolean;
  presenceManagerOpen: boolean;
  onOpenConnect: () => void;
  onTogglePresenceOverlay: () => void;
  onOpenPresenceManager: () => void;
  onToggleExpandAll: () => void;
  onFit: () => void;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onOpenSearch: () => void;
}

export function TopBar({
  state,
  zoom,
  anyExpanded,
  presenceOverlayOn,
  presenceManagerOpen,
  onOpenConnect,
  onTogglePresenceOverlay,
  onOpenPresenceManager,
  onToggleExpandAll,
  onFit,
  onZoomIn,
  onZoomOut,
  onOpenSearch,
}: TopBarProps) {
  const { presence, provenance } = state;
  const attentionLabel = presence.known
    ? state.coglets[presence.attention]?.label ?? presence.attention
    : 'unknown';
  const heldTotal = Object.values(state.coglets).reduce(
    (sum, c) => sum + c.heldMessages.length,
    0,
  );

  return (
    <header className="obs-topbar">
      <div className="brand-lockup">
        <div className="brand-mark">
          <SoftmaxFaceSvg expression={state.telemetry.macFaceExpression} size={22} />
        </div>
        <div className="brand-text">
          <span className="brand-title">Cogservatory</span>
          <span className="brand-sub">Cogent Instrument</span>
        </div>
      </div>

      <button
        type="button"
        className="cogent-pill interactive"
        onClick={onOpenConnect}
        title="Browse Cogents, load real traces, or connect to devices"
      >
        <span
          className="dot-live"
          style={{
            background: provenance.mode === 'synthetic' ? '#F5B77E' : '#87EFBC',
            boxShadow:
              provenance.mode === 'synthetic'
                ? '0 0 10px rgba(245,183,126,0.7)'
                : '0 0 10px rgba(135,239,188,0.85)',
          }}
        />
        <strong>{presence.cogentName}</strong>
        <code>{presence.cogentId}</code>
        <ChevronDown size={13} style={{ color: 'var(--ink-muted)' }} />
      </button>

      <button
        type="button"
        className={`provenance-pill mode-${provenance.mode}`}
        onClick={onOpenConnect}
        title={`${provenance.detail} — click to switch data source`}
      >
        {provenance.mode === 'live-observer' ? (
          <Radio size={11} />
        ) : provenance.mode === 'real-trace' ? (
          <ShieldCheck size={11} />
        ) : (
          <Sparkles size={11} />
        )}
        <span>{provenance.label}</span>
      </button>

      <button
        type="button"
        className={`presence-hud-btn ${presenceManagerOpen ? 'open' : ''}`}
        aria-pressed={presenceManagerOpen}
        onClick={onOpenPresenceManager}
        title="Toggle Presence & Attention panel (ADR-0036)"
      >
        <span>◉ Presence</span>
        {presence.known ? (
          <>
            <span
              className="presence-pips"
              aria-label={`${presence.present.length} of ${presence.limit} present`}
            >
              {Array.from({ length: presence.limit }).map((_, i) => (
                <span
                  key={i}
                  className={`presence-pip ${i < presence.present.length ? 'filled' : ''}`}
                />
              ))}
            </span>
            <span className="presence-hud-meta">
              {presence.present.length}/{presence.limit} · {attentionLabel}
              {heldTotal > 0 ? ` · ${heldTotal}h` : ''}
            </span>
          </>
        ) : (
          <span className="presence-hud-meta">unknown</span>
        )}
      </button>

      <div className="topbar-spacer" />

      <div className={`lod-badge ${anyExpanded || zoom >= 1.12 ? 'xray' : ''}`}>
        <Layers size={12} />
        {anyExpanded || zoom >= 1.12 ? 'X-RAY' : 'MACRO'}
      </div>

      <div className="toolbar-group">
        <button
          type="button"
          className={`icon-btn ${presenceOverlayOn ? 'active' : ''}`}
          onClick={onTogglePresenceOverlay}
          title="Toggle Presence halo overlay (P)"
        >
          {presenceOverlayOn ? <Eye size={13} /> : <EyeOff size={13} />}
          Halos
        </button>
        <button
          type="button"
          className={`icon-btn ${anyExpanded ? 'active' : ''}`}
          onClick={onToggleExpandAll}
          title="Toggle Runtime X-Ray for all runtimes (X)"
        >
          <Layers size={13} />
          {anyExpanded ? 'Collapse' : 'X-Ray All'}
        </button>
      </div>

      <div className="toolbar-group">
        <button type="button" className="icon-btn" onClick={onOpenSearch} title="Search topology (⌘K or /)">
          <Search size={13} />
          Find
          <kbd>⌘K</kbd>
        </button>
        <button type="button" className="icon-btn" onClick={onZoomOut} aria-label="Zoom out">
          <Minus size={13} />
        </button>
        <span className="zoom-readout">{Math.round(zoom * 100)}%</span>
        <button type="button" className="icon-btn" onClick={onZoomIn} aria-label="Zoom in">
          <Plus size={13} />
        </button>
        <button type="button" className="icon-btn" onClick={onFit} title="Fit all runtimes (F)">
          <Maximize size={13} />
          Fit
        </button>
      </div>
    </header>
  );
}
