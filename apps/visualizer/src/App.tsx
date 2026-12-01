import { useCallback, useEffect, useState } from 'react';
import { Canvas } from './components/Canvas';
import { CommandPalette } from './components/CommandPalette';
import { ConnectModal } from './components/ConnectModal';
import {
  ContextMenu,
  type CogletInspectorTab,
  type ContextMenuState,
} from './components/ContextMenu';
import { InspectorDrawer } from './components/InspectorDrawer';
import { TopBar } from './components/TopBar';
import { TransportDock } from './components/TransportDock';
import {
  attachDeviceToState,
  detachDeviceFromState,
  type CogentCatalogItem,
  type EnrollableDevice,
} from './model/catalog';
import {
  buildStateAtStep,
  sandboxFlushCheckIn,
  sandboxPushPatch,
  sandboxRequestPresence,
  sandboxSetAttention,
  sandboxStepCogletOnce,
  sandboxTogglePartition,
  sandboxTogglePauseCoglet,
  sandboxTogglePresence,
  sandboxTriggerVoicePrompt,
} from './model/engine';
import { getScenarioById } from './model/scenarios';
import {
  buildStateFromRealTrace,
  parseTracePayload,
  type ParsedRealTrace,
} from './model/traceLoader';
import type { MessageEvent, ObservatoryState, SelectionTarget } from './model/types';

export function App() {
  const [state, setState] = useState<ObservatoryState>(() =>
    buildStateAtStep('make-torus', 0),
  );
  const [activeRealTrace, setActiveRealTrace] = useState<ParsedRealTrace | null>(null);
  const [liveObserverUrl, setLiveObserverUrl] = useState<string | null>(null);
  const [playing, setPlaying] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [zoom, setZoom] = useState(0.84);
  const [pan, setPan] = useState({ x: 32, y: 12 });
  const [expandedRuntimes, setExpandedRuntimes] = useState<Record<string, boolean>>({});
  const [presenceOverlayOn, setPresenceOverlayOn] = useState(true);
  const [selection, setSelection] = useState<SelectionTarget>(null);
  const [inspectedTarget, setInspectedTarget] = useState<SelectionTarget>(null);
  const [inspectorTab, setInspectorTab] = useState<CogletInspectorTab>('anatomy');
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [connectOpen, setConnectOpen] = useState(false);
  const [busOpen, setBusOpen] = useState(false);
  const [highlightedCorr, setHighlightedCorr] = useState<string | null>(null);

  const openInspector = useCallback((target: SelectionTarget, tab?: CogletInspectorTab) => {
    setSelection(target);
    setInspectedTarget(target);
    if (tab) setInspectorTab(tab);
    setContextMenu(null);
  }, []);

  // Auto-hide toast after 4.2s
  useEffect(() => {
    if (!state.toast) return;
    const t = window.setTimeout(() => {
      setState((prev) => (prev.toast?.id === state.toast?.id ? { ...prev, toast: null } : prev));
    }, 4200);
    return () => window.clearTimeout(t);
  }, [state.toast]);

  // Fit all runtimes cleanly inside the visible canvas above the Transport Dock
  const fitAll = useCallback(
    (
      overrideExpanded?: Record<string, boolean>,
      overrideRuntimes?: ObservatoryState['runtimes'],
    ) => {
      const exp = overrideExpanded ?? expandedRuntimes;
      const rts = Object.values(overrideRuntimes ?? state.runtimes);
      if (!rts.length) return;
      const vw = window.innerWidth - (inspectedTarget ? 430 : 0);
      const vh = window.innerHeight - 56 - (busOpen ? 336 : 132);
      const minX = Math.min(...rts.map((r) => r.position.x));
      const minY = Math.min(...rts.map((r) => r.position.y));
      const maxX = Math.max(...rts.map((r) => r.position.x + (exp[r.id] ? 650 : 372)));
      const maxY = Math.max(...rts.map((r) => r.position.y + (exp[r.id] ? 400 : 285)));
      const padX = 48;
      const padY = 44;
      const nextZoom = Math.max(
        0.46,
        Math.min(
          0.98,
          (vw - padX * 2) / Math.max(1, maxX - minX),
          (vh - padY * 2) / Math.max(1, maxY - minY),
        ),
      );
      setZoom(nextZoom);
      setPan({
        x: (vw - (maxX - minX) * nextZoom) / 2 - minX * nextZoom,
        y: (vh - (maxY - minY) * nextZoom) / 2 - minY * nextZoom,
      });
    },
    [state.runtimes, expandedRuntimes, inspectedTarget, busOpen],
  );

  useEffect(() => {
    fitAll({});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Poll live local tools/visualizer/server.py observer when connected
  useEffect(() => {
    if (!liveObserverUrl) return;
    let cancelled = false;
    const poll = async () => {
      try {
        const res = await fetch('/__cogservatory/live-snapshot', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ url: liveObserverUrl }),
        });
        if (!res.ok || cancelled) return;
        const json = await res.json();
        if (!Array.isArray(json.records) || json.records.length === 0) return;
        const parsed = parseTracePayload(json, {
          id: 'live-observer',
          label: 'Live cogletd Observer',
          sourcePath: liveObserverUrl.split('#')[0],
          mode: 'live-observer',
        });
        if (cancelled) return;
        setActiveRealTrace(parsed);
        setState(buildStateFromRealTrace(parsed, parsed.records.length - 1));
      } catch {
        // Keep last state visible; transient poll errors recover on next tick
      }
    };
    const id = window.setInterval(poll, 1500);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [liveObserverUrl]);

  // Playback timer (supports both simulated scenarios & real traces!)
  useEffect(() => {
    if (!playing) return;
    const total = activeRealTrace
      ? activeRealTrace.records.length
      : getScenarioById(state.scenarioId).steps.length;
    if (state.stepIndex >= total) {
      setPlaying(false);
      return;
    }
    const timer = window.setTimeout(() => {
      if (activeRealTrace) {
        setState(buildStateFromRealTrace(activeRealTrace, state.stepIndex));
      } else {
        setState((prev) => {
          const sc = getScenarioById(prev.scenarioId);
          if (prev.stepIndex >= sc.steps.length) return prev;
          const next = buildStateAtStep(prev.scenarioId, prev.stepIndex + 1);
          for (const [id, rt] of Object.entries(prev.runtimes)) {
            if (next.runtimes[id]) next.runtimes[id].position = { ...rt.position };
          }
          return next;
        });
      }
    }, Math.round(2100 / speed));
    return () => window.clearTimeout(timer);
  }, [playing, activeRealTrace, state.scenarioId, state.stepIndex, speed]);

  const seekStep = useCallback(
    (scenarioId: string, step: number) => {
      if (activeRealTrace) {
        const idx = Math.max(0, Math.min(activeRealTrace.records.length - 1, step - 1));
        setState(buildStateFromRealTrace(activeRealTrace, idx));
        return;
      }
      setState((prev) => {
        const next = buildStateAtStep(scenarioId, step);
        for (const [id, rt] of Object.entries(prev.runtimes)) {
          if (next.runtimes[id]) next.runtimes[id].position = { ...rt.position };
        }
        return next;
      });
    },
    [activeRealTrace],
  );

  const installRealTrace = useCallback(
    (parsed: ParsedRealTrace, initialIdx?: number) => {
      setPlaying(false);
      setHighlightedCorr(null);
      setInspectedTarget(null);
      setSelection(null);
      setActiveRealTrace(parsed);
      const startIdx = initialIdx ?? parsed.records.length - 1;
      const nextState = buildStateFromRealTrace(parsed, startIdx);
      const nextExpanded = { 'trace-runtime': true };
      setExpandedRuntimes(nextExpanded);
      setState(nextState);
      window.setTimeout(() => fitAll(nextExpanded, nextState.runtimes), 40);
    },
    [fitAll],
  );

  const handleLoadRepoFixture = async (fixtureId: string, label: string, file: string) => {
    const res = await fetch(`/__cogservatory/fixtures/${encodeURIComponent(fixtureId)}`);
    const json = await res.json();
    if (!res.ok) throw new Error(json.error ?? 'Failed to fetch fixture');
    setLiveObserverUrl(null);
    const parsed = parseTracePayload(json, {
      id: fixtureId,
      label,
      sourcePath: file,
      mode: 'real-trace',
    });
    installRealTrace(parsed, 0);
  };

  const handleUploadTraceFile = async (file: File) => {
    const raw = await file.text();
    const json = JSON.parse(raw);
    setLiveObserverUrl(null);
    const parsed = parseTracePayload(json, {
      id: `upload:${file.name}`,
      label: file.name,
      sourcePath: file.name,
      mode: 'real-trace',
    });
    installRealTrace(parsed, 0);
  };

  const handleConnectLiveObserver = async (launchUrl: string) => {
    const res = await fetch('/__cogservatory/live-snapshot', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ url: launchUrl }),
    });
    const json = await res.json();
    if (!res.ok) throw new Error(json.error ?? `Observer returned HTTP ${res.status}`);
    const parsed = parseTracePayload(json, {
      id: 'live-observer',
      label: 'Live cogletd Observer',
      sourcePath: launchUrl.split('#')[0],
      mode: 'live-observer',
    });
    setLiveObserverUrl(launchUrl);
    installRealTrace(parsed, parsed.records.length - 1);
  };

  const handleSelectCogent = (item: CogentCatalogItem) => {
    setPlaying(false);
    setLiveObserverUrl(null);
    setActiveRealTrace(null);
    setHighlightedCorr(null);
    setInspectedTarget(null);
    setSelection(null);
    setExpandedRuntimes({});
    const nextState = item.build();
    setState(nextState);
    window.setTimeout(() => fitAll({}, nextState.runtimes), 40);
  };

  const handleSelectScenario = (scenarioId: string) => {
    setPlaying(false);
    setLiveObserverUrl(null);
    setActiveRealTrace(null);
    setHighlightedCorr(null);
    const nextState = buildStateAtStep(scenarioId, 0);
    setState(nextState);
  };

  const handleStepForward = useCallback(() => {
    setPlaying(false);
    const total = activeRealTrace
      ? activeRealTrace.records.length
      : getScenarioById(state.scenarioId).steps.length;
    if (state.stepIndex < total) {
      seekStep(state.scenarioId, state.stepIndex + 1);
    }
  }, [activeRealTrace, state.scenarioId, state.stepIndex, seekStep]);

  const handleStepBack = useCallback(() => {
    setPlaying(false);
    const minStep = activeRealTrace ? 1 : 0;
    if (state.stepIndex > minStep) {
      seekStep(state.scenarioId, state.stepIndex - 1);
    }
  }, [activeRealTrace, state.scenarioId, state.stepIndex, seekStep]);

  const handleTogglePlay = useCallback(() => {
    const total = activeRealTrace
      ? activeRealTrace.records.length
      : getScenarioById(state.scenarioId).steps.length;
    if (!playing && state.stepIndex >= total) {
      seekStep(state.scenarioId, activeRealTrace ? 1 : 0);
      setPlaying(true);
      return;
    }
    setPlaying((p) => !p);
  }, [playing, activeRealTrace, state.scenarioId, state.stepIndex, seekStep]);

  const handleToggleExpand = useCallback(
    (runtimeId: string) => {
      const willExpand = !expandedRuntimes[runtimeId];
      const nextExpanded = { ...expandedRuntimes, [runtimeId]: willExpand };
      setExpandedRuntimes(nextExpanded);

      if (willExpand) {
        setState((prev) => {
          const copy = structuredClone(prev);
          const target = copy.runtimes[runtimeId];
          if (!target) return prev;
          const rightEdge = target.position.x + 690;
          for (const other of Object.values(copy.runtimes)) {
            if (other.id === runtimeId) continue;
            const sameBand = Math.abs(other.position.y - target.position.y) < 320;
            if (sameBand && other.position.x > target.position.x && other.position.x < rightEdge) {
              const delta = rightEdge - other.position.x;
              for (const shift of Object.values(copy.runtimes)) {
                if (
                  shift.id !== runtimeId &&
                  Math.abs(shift.position.y - target.position.y) < 320 &&
                  shift.position.x >= other.position.x
                ) {
                  shift.position.x += delta;
                }
              }
              break;
            }
          }
          window.setTimeout(() => fitAll(nextExpanded, copy.runtimes), 40);
          return copy;
        });
      }
    },
    [expandedRuntimes, fitAll],
  );

  const anyExpanded = Object.values(expandedRuntimes).some(Boolean);

  const handleToggleExpandAll = useCallback(() => {
    const nextVal = !anyExpanded;
    const nextMap: Record<string, boolean> = {};
    for (const id of Object.keys(state.runtimes)) nextMap[id] = nextVal;
    setExpandedRuntimes(nextMap);
    if (nextVal && state.runtimes.mac && state.runtimes.hosted) {
      setState((prev) => {
        const copy = structuredClone(prev);
        if (copy.runtimes.mac) copy.runtimes.mac.position = { x: 40, y: 50 };
        if (copy.runtimes.hosted) copy.runtimes.hosted.position = { x: 740, y: 40 };
        if (copy.runtimes.phone) copy.runtimes.phone.position = { x: 1440, y: 50 };
        if (copy.runtimes.dog) copy.runtimes.dog.position = { x: 160, y: 510 };
        if (copy.runtimes.universe) copy.runtimes.universe.position = { x: 960, y: 510 };
        window.setTimeout(() => fitAll(nextMap, copy.runtimes), 40);
        return copy;
      });
    } else {
      window.setTimeout(() => fitAll(nextMap), 40);
    }
  }, [anyExpanded, state.runtimes, fitAll]);

  const focusRuntime = useCallback(
    (runtimeId: string) => {
      const rt = state.runtimes[runtimeId];
      if (!rt) return;
      setExpandedRuntimes((prev) => ({ ...prev, [runtimeId]: true }));
      const targetZoom = 1.0;
      const vw = window.innerWidth - (inspectedTarget ? 420 : 0);
      const vh = window.innerHeight - 190;
      setZoom(targetZoom);
      setPan({
        x: vw / 2 - (rt.position.x + 325) * targetZoom,
        y: vh / 2 - (rt.position.y + 185) * targetZoom,
      });
    },
    [state.runtimes, inspectedTarget],
  );

  // Global keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setSearchOpen(false);
        setConnectOpen(false);
        setContextMenu(null);
        setInspectedTarget(null);
        setSelection(null);
        setHighlightedCorr(null);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setSearchOpen((v) => !v);
        return;
      }
      if ((e.target as HTMLElement)?.matches('input,textarea,select')) return;
      if (e.key === '/') {
        e.preventDefault();
        setSearchOpen(true);
      } else if (e.key === ' ') {
        e.preventDefault();
        handleTogglePlay();
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        handleStepForward();
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault();
        handleStepBack();
      } else if (e.key.toLowerCase() === 'f') {
        fitAll();
      } else if (e.key.toLowerCase() === 'p') {
        setPresenceOverlayOn((v) => !v);
      } else if (e.key.toLowerCase() === 'x') {
        handleToggleExpandAll();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [handleTogglePlay, handleStepForward, handleStepBack, fitAll, handleToggleExpandAll]);

  const handleMoveRuntime = useCallback((runtimeId: string, pos: { x: number; y: number }) => {
    setState((prev) => {
      const rt = prev.runtimes[runtimeId];
      if (!rt) return prev;
      return {
        ...prev,
        runtimes: {
          ...prev.runtimes,
          [runtimeId]: { ...rt, position: pos },
        },
      };
    });
  }, []);

  const handleSelectMessage = (msg: MessageEvent) => {
    setHighlightedCorr((prev) => (prev === msg.correlationId ? null : msg.correlationId));
    if (state.coglets[msg.toId]) {
      openInspector({ kind: 'coglet', id: msg.toId });
    }
  };

  return (
    <div className="obs-shell">
      <TopBar
        state={state}
        zoom={zoom}
        anyExpanded={anyExpanded}
        presenceOverlayOn={presenceOverlayOn}
        presenceManagerOpen={inspectedTarget?.kind === 'presence'}
        onOpenConnect={() => setConnectOpen(true)}
        onTogglePresenceOverlay={() => setPresenceOverlayOn((v) => !v)}
        onOpenPresenceManager={() =>
          setInspectedTarget((prev) => (prev?.kind === 'presence' ? null : { kind: 'presence' }))
        }
        onToggleExpandAll={handleToggleExpandAll}
        onFit={() => fitAll()}
        onZoomIn={() => setZoom((z) => Math.min(1.85, Number((z * 1.18).toFixed(2))))}
        onZoomOut={() => setZoom((z) => Math.max(0.42, Number((z / 1.18).toFixed(2))))}
        onOpenSearch={() => setSearchOpen(true)}
      />

      {state.toast && (
        <div className={`obs-toast tone-${state.toast.tone}`} role="status">
          <span>{state.toast.text}</span>
        </div>
      )}

      <Canvas
        state={state}
        zoom={zoom}
        pan={pan}
        expandedRuntimes={expandedRuntimes}
        autoXrayByZoom={zoom >= 1.15}
        selection={selection}
        presenceOverlayOn={presenceOverlayOn}
        busOpen={busOpen}
        highlightedCorrelationId={highlightedCorr}
        onPanZoomChange={({ zoom: z, pan: p }) => {
          setZoom(z);
          setPan(p);
          setContextMenu(null);
        }}
        onMoveRuntime={handleMoveRuntime}
        onToggleExpand={handleToggleExpand}
        onSelect={(target) => {
          setSelection(target);
          setContextMenu(null);
        }}
        onInspect={(target) => openInspector(target)}
        onContextMenu={(menu) => setContextMenu(menu)}
        onClearInteraction={() => {
          setSelection(null);
          setContextMenu(null);
        }}
        onTogglePresence={(cid) => setState((prev) => sandboxTogglePresence(prev, cid))}
        onTogglePartition={(rid) => setState((prev) => sandboxTogglePartition(prev, rid))}
      />

      <InspectorDrawer
        state={state}
        selection={inspectedTarget}
        initialTab={inspectorTab}
        busOpen={busOpen}
        onClose={() => setInspectedTarget(null)}
        onSelect={(target) => openInspector(target)}
        onTogglePresence={(cid) => setState((prev) => sandboxTogglePresence(prev, cid))}
        onSetAttention={(rid) => setState((prev) => sandboxSetAttention(prev, rid))}
        onRequestPresence={(cid) => setState((prev) => sandboxRequestPresence(prev, cid))}
        onFlushCheckIn={(cid) => setState((prev) => sandboxFlushCheckIn(prev, cid))}
        onTogglePauseCoglet={(cid) => setState((prev) => sandboxTogglePauseCoglet(prev, cid))}
        onStepCogletOnce={(cid) => setState((prev) => sandboxStepCogletOnce(prev, cid))}
        onPushPatch={(cid) => setState((prev) => sandboxPushPatch(prev, cid))}
        onTogglePartition={(rid) => setState((prev) => sandboxTogglePartition(prev, rid))}
      />

      <ContextMenu
        menu={contextMenu}
        state={state}
        expandedRuntimes={expandedRuntimes}
        onClose={() => setContextMenu(null)}
        onInspect={openInspector}
        onToggleExpand={handleToggleExpand}
        onFocusRuntime={focusRuntime}
        onTogglePartition={(rid) => setState((prev) => sandboxTogglePartition(prev, rid))}
        onTogglePresence={(cid) => setState((prev) => sandboxTogglePresence(prev, cid))}
        onSetAttention={(rid) => setState((prev) => sandboxSetAttention(prev, rid))}
        onRequestPresence={(cid) => setState((prev) => sandboxRequestPresence(prev, cid))}
        onFlushCheckIn={(cid) => setState((prev) => sandboxFlushCheckIn(prev, cid))}
        onTogglePauseCoglet={(cid) => setState((prev) => sandboxTogglePauseCoglet(prev, cid))}
        onStepCogletOnce={(cid) => setState((prev) => sandboxStepCogletOnce(prev, cid))}
        onPushPatch={(cid) => setState((prev) => sandboxPushPatch(prev, cid))}
      />

      <TransportDock
        state={state}
        playing={playing}
        speed={speed}
        busOpen={busOpen}
        highlightedCorrelationId={highlightedCorr}
        onToggleBus={() => setBusOpen((v) => !v)}
        onOpenConnect={() => setConnectOpen(true)}
        onSelectScenario={handleSelectScenario}
        onTogglePlay={handleTogglePlay}
        onStepBack={handleStepBack}
        onStepForward={handleStepForward}
        onReset={() => {
          setPlaying(false);
          setHighlightedCorr(null);
          seekStep(state.scenarioId, activeRealTrace ? 1 : 0);
        }}
        onSeekStep={(s) => {
          setPlaying(false);
          seekStep(state.scenarioId, s);
        }}
        onCycleSpeed={() => setSpeed((s) => (s === 1 ? 2 : s === 2 ? 0.5 : 1))}
        onSelectMessage={handleSelectMessage}
        onTriggerVoice={(text) => setState((prev) => sandboxTriggerVoicePrompt(prev, text))}
        onFlushAllCheckIns={() => setState((prev) => sandboxFlushCheckIn(prev))}
      />

      <ConnectModal
        open={connectOpen}
        state={state}
        liveObserverUrl={liveObserverUrl}
        onClose={() => setConnectOpen(false)}
        onSelectCogent={handleSelectCogent}
        onLoadRepoFixture={handleLoadRepoFixture}
        onUploadTraceFile={handleUploadTraceFile}
        onConnectLiveObserver={handleConnectLiveObserver}
        onDisconnectLiveObserver={() => setLiveObserverUrl(null)}
        onAttachDevice={(dev: EnrollableDevice) => {
          setState((prev) => {
            const next = attachDeviceToState(prev, dev);
            window.setTimeout(() => fitAll(undefined, next.runtimes), 40);
            return next;
          });
        }}
        onDetachDevice={(rid: string) => {
          setState((prev) => detachDeviceFromState(prev, rid));
        }}
        onFocusRuntime={focusRuntime}
      />

      <CommandPalette
        open={searchOpen}
        state={state}
        onClose={() => setSearchOpen(false)}
        onSelectTarget={(target, rtId) => {
          openInspector(target);
          if (rtId) focusRuntime(rtId);
        }}
        onSelectScenario={handleSelectScenario}
      />
    </div>
  );
}

export default App;
