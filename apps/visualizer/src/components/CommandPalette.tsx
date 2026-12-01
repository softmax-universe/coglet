import { useEffect, useMemo, useRef, useState } from 'react';
import { Search } from 'lucide-react';
import { SCENARIOS } from '../model/scenarios';
import type { ObservatoryState, SelectionTarget } from '../model/types';

interface CommandPaletteProps {
  open: boolean;
  state: ObservatoryState;
  onClose: () => void;
  onSelectTarget: (target: SelectionTarget, focusRuntimeId?: string) => void;
  onSelectScenario: (scenarioId: string) => void;
}

export function CommandPalette({
  open,
  state,
  onClose,
  onSelectTarget,
  onSelectScenario,
}: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (open) {
      setQuery('');
      setTimeout(() => inputRef.current?.focus(), 10);
    }
  }, [open]);

  const items = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list: Array<{
      id: string;
      badge: string;
      title: string;
      subtitle: string;
      action: () => void;
    }> = [];

    for (const rt of Object.values(state.runtimes)) {
      list.push({
        id: `rt:${rt.id}`,
        badge: 'RUNTIME',
        title: rt.label,
        subtitle: `${rt.location} · ${rt.subtitle}`,
        action: () => onSelectTarget({ kind: 'runtime', id: rt.id }, rt.id),
      });
    }
    for (const c of Object.values(state.coglets)) {
      list.push({
        id: `cog:${c.id}`,
        badge: c.kind.toUpperCase(),
        title: c.label,
        subtitle: `${c.id} · step #${c.step} · ${c.role}`,
        action: () => onSelectTarget({ kind: 'coglet', id: c.id }, c.runtimeId),
      });
    }
    for (const adp of Object.values(state.adapters)) {
      list.push({
        id: `adp:${adp.id}`,
        badge: 'ADAPTER',
        title: `${adp.label} (${adp.mountPath})`,
        subtitle: adp.summary,
        action: () => onSelectTarget({ kind: 'adapter', id: adp.id }, adp.runtimeId),
      });
    }
    for (const sc of SCENARIOS) {
      list.push({
        id: `sc:${sc.id}`,
        badge: 'SCENARIO',
        title: sc.title,
        subtitle: sc.subtitle,
        action: () => onSelectScenario(sc.id),
      });
    }

    if (!q) return list.slice(0, 14);
    return list.filter(
      (item) =>
        item.title.toLowerCase().includes(q) ||
        item.subtitle.toLowerCase().includes(q) ||
        item.badge.toLowerCase().includes(q),
    );
  }, [query, state, onSelectTarget, onSelectScenario]);

  if (!open) return null;

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="command-dialog"
        role="dialog"
        aria-label="Search Cogservatory"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="command-input-wrap">
          <Search size={16} style={{ color: 'var(--mint)' }} />
          <input
            ref={inputRef}
            className="command-input"
            placeholder="Jump to runtime, coglet, /net/ adapter, or scenario…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && items[0]) {
                e.preventDefault();
                items[0].action();
                onClose();
              }
            }}
          />
          <kbd
            style={{
              fontFamily: 'var(--font-mono)',
              fontSize: 10,
              color: 'var(--ink-muted)',
            }}
          >
            ESC
          </kbd>
        </div>
        <div className="command-results">
          {items.length === 0 ? (
            <div style={{ padding: 14, color: 'var(--ink-muted)', textAlign: 'center' }}>
              No matching objects
            </div>
          ) : (
            items.map((item) => (
              <button
                key={item.id}
                type="button"
                className="command-item"
                onClick={() => {
                  item.action();
                  onClose();
                }}
              >
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{item.title}</div>
                  <div
                    style={{
                      fontSize: 11,
                      color: 'var(--ink-muted)',
                      whiteSpace: 'nowrap',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      maxWidth: 410,
                    }}
                  >
                    {item.subtitle}
                  </div>
                </div>
                <span className="micro-tag mint">{item.badge}</span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
