import {
  ChevronDown,
  ChevronUp,
  Mic,
  Pause,
  Play,
  RotateCcw,
  Send,
  SkipBack,
  SkipForward,
  Terminal,
} from 'lucide-react';
import { SCENARIOS, getScenarioById } from '../model/scenarios';
import type { MessageEvent, ObservatoryState } from '../model/types';

interface TransportDockProps {
  state: ObservatoryState;
  playing: boolean;
  speed: number;
  busOpen: boolean;
  highlightedCorrelationId: string | null;
  onToggleBus: () => void;
  onOpenConnect: () => void;
  onSelectScenario: (id: string) => void;
  onTogglePlay: () => void;
  onStepBack: () => void;
  onStepForward: () => void;
  onReset: () => void;
  onSeekStep: (step: number) => void;
  onCycleSpeed: () => void;
  onSelectMessage: (msg: MessageEvent) => void;
  onTriggerVoice: (prompt: string) => void;
  onFlushAllCheckIns: () => void;
}

const CHANNEL_COLOR: Record<MessageEvent['channel'], string> = {
  frontend: '#87EFBC',
  manage: '#63D2F5',
  optimizer: '#FF8F6B',
  presence: '#F5B77E',
};

export function TransportDock({
  state,
  playing,
  speed,
  busOpen,
  highlightedCorrelationId,
  onToggleBus,
  onOpenConnect,
  onSelectScenario,
  onTogglePlay,
  onStepBack,
  onStepForward,
  onReset,
  onSeekStep,
  onCycleSpeed,
  onSelectMessage,
  onTriggerVoice,
  onFlushAllCheckIns,
}: TransportDockProps) {
  const isReal = state.provenance.mode !== 'synthetic';
  const scenario = getScenarioById(state.scenarioId);
  const totalSteps = state.totalStepsOverride ?? scenario.steps.length;

  return (
    <section className="transport-dock" aria-label="Simulation Transport and Message Bus">
      {/* Narrative Story Strip */}
      <div className="narrative-strip">
        <span className="narrative-badge">
          {isReal ? state.provenance.label : scenario.badge}
        </span>
        <div className="narrative-copy">
          <strong>{state.narrativeTitle}</strong>
          <span title={state.narrativeBody}>{state.narrativeBody}</span>
        </div>
        {!isReal && (
          <>
            <button
              type="button"
              className="mini-pill-btn"
              onClick={() => onTriggerVoice('Rotate the torus 45 degrees')}
              title="Inject live voice utterance into Mac Face"
            >
              <Mic size={11} style={{ color: '#87EFBC' }} />
              Speak
            </button>
            <button
              type="button"
              className="mini-pill-btn"
              onClick={onFlushAllCheckIns}
              title="Deliver all held absent coglet check-ins"
            >
              <Send size={11} style={{ color: '#F5B77E' }} />
              Check-In
            </button>
          </>
        )}
        <button
          type="button"
          className={`mini-pill-btn ${busOpen ? 'xray-on' : ''}`}
          onClick={onToggleBus}
        >
          <Terminal size={11} />
          Bus ({state.messages.length})
          {busOpen ? <ChevronDown size={11} /> : <ChevronUp size={11} />}
        </button>
      </div>

      {/* Main Controls Row */}
      <div className="transport-main">
        {isReal ? (
          <div className="scenario-pills">
            <button
              type="button"
              className="scenario-pill active"
              onClick={onOpenConnect}
            >
              {state.presence.cogentName}
            </button>
            <button
              type="button"
              className="scenario-pill"
              onClick={onOpenConnect}
            >
              Switch Cogent / Source…
            </button>
          </div>
        ) : (
          <div className="scenario-pills" role="tablist" aria-label="Scenarios">
            {SCENARIOS.map((sc) => (
              <button
                key={sc.id}
                type="button"
                role="tab"
                aria-selected={sc.id === scenario.id}
                className={`scenario-pill ${sc.id === scenario.id ? 'active' : ''}`}
                onClick={() => onSelectScenario(sc.id)}
                title={sc.subtitle}
              >
                {sc.shortTitle}
              </button>
            ))}
          </div>
        )}

        <div className="playback-controls">
          <button type="button" className="icon-btn" onClick={onReset} title="Reset to start">
            <RotateCcw size={13} />
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={onStepBack}
            disabled={state.stepIndex <= (isReal ? 1 : 0)}
            title="Previous step (←)"
          >
            <SkipBack size={14} />
          </button>
          <button
            type="button"
            className="play-btn"
            onClick={onTogglePlay}
            aria-label={playing ? 'Pause playback' : 'Play playback'}
            title="Play / Pause (Space)"
          >
            {playing ? <Pause size={14} /> : <Play size={14} />}
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={onStepForward}
            disabled={state.stepIndex >= totalSteps}
            title="Next step (→)"
          >
            <SkipForward size={14} />
          </button>
          <button
            type="button"
            className="mini-pill-btn"
            onClick={onCycleSpeed}
            title="Cycle playback speed"
          >
            {speed}×
          </button>
        </div>

        <div className="step-scrubber">
          <div className="step-dots">
            {Array.from({ length: totalSteps }).map((_, idx) => {
              const stepNum = idx + 1;
              const title = isReal ? `Recorded step #${idx}` : scenario.steps[idx]?.title ?? `Step ${stepNum}`;
              return (
                <button
                  key={stepNum}
                  type="button"
                  className={`step-dot ${
                    state.stepIndex === stepNum
                      ? 'current'
                      : state.stepIndex > stepNum
                        ? 'done'
                        : ''
                  }`}
                  title={title}
                  onClick={() => onSeekStep(stepNum)}
                />
              );
            })}
          </div>
          <span className="step-counter">
            Step {state.stepIndex} / {totalSteps}
          </span>
        </div>
      </div>

      {/* Expandable Correlation Message Bus */}
      {busOpen && (
        <div className="bus-panel">
          {state.messages.length === 0 ? (
            <div style={{ padding: '10px 4px', color: 'var(--ink-muted)', fontSize: 11.5 }}>
              No messages emitted yet. Press <strong>Play</strong> or <strong>Step Forward</strong> to watch
              messages route across the peered mesh.
            </div>
          ) : (
            state.messages.map((m) => (
              <button
                key={m.id}
                type="button"
                className={`bus-row ${
                  highlightedCorrelationId === m.correlationId ? 'active-corr' : ''
                }`}
                onClick={() => onSelectMessage(m)}
              >
                <span style={{ color: 'var(--ink-muted)' }}>{m.timestamp}</span>
                <span style={{ color: CHANNEL_COLOR[m.channel], textTransform: 'uppercase' }}>
                  ● {m.channel}
                </span>
                <strong style={{ color: 'var(--ink-primary)' }}>{m.opName}</strong>
                <span>
                  {m.fromId} → {m.toId}
                </span>
                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                  {m.summary}
                </span>
                <span
                  className={`micro-tag ${
                    m.deliveryState === 'held' ? 'orange' : 'mint'
                  }`}
                  style={{ textAlign: 'center' }}
                >
                  {m.deliveryState.toUpperCase()}
                </span>
              </button>
            ))
          )}
        </div>
      )}
    </section>
  );
}
