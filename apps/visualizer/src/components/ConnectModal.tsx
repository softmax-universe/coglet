import { useEffect, useRef, useState } from 'react';
import {
  CheckCircle2,
  Cpu,
  FileJson,
  HardDrive,
  Link2,
  Plus,
  Radio,
  ShieldCheck,
  Sparkles,
  Unplug,
  Upload,
  X,
} from 'lucide-react';
import {
  COGENT_CATALOG,
  ENROLLABLE_DEVICES,
  type CogentCatalogItem,
  type EnrollableDevice,
} from '../model/catalog';
import type { ObservatoryState } from '../model/types';

interface FixtureMeta {
  id: string;
  label: string;
  description: string;
  file: string;
  available: boolean;
  sizeBytes: number;
}

interface ConnectModalProps {
  open: boolean;
  state: ObservatoryState;
  liveObserverUrl: string | null;
  onClose: () => void;
  onSelectCogent: (item: CogentCatalogItem) => void;
  onLoadRepoFixture: (fixtureId: string, label: string, file: string) => Promise<void>;
  onUploadTraceFile: (file: File) => Promise<void>;
  onConnectLiveObserver: (launchUrl: string) => Promise<void>;
  onDisconnectLiveObserver: () => void;
  onAttachDevice: (device: EnrollableDevice) => void;
  onDetachDevice: (runtimeId: string) => void;
  onFocusRuntime: (runtimeId: string) => void;
}

export function ConnectModal({
  open,
  state,
  liveObserverUrl,
  onClose,
  onSelectCogent,
  onLoadRepoFixture,
  onUploadTraceFile,
  onConnectLiveObserver,
  onDisconnectLiveObserver,
  onAttachDevice,
  onDetachDevice,
  onFocusRuntime,
}: ConnectModalProps) {
  const [tab, setTab] = useState<'cogents' | 'devices'>('cogents');
  const [fixtures, setFixtures] = useState<FixtureMeta[]>([]);
  const [observerInput, setObserverInput] = useState(liveObserverUrl ?? '');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setErrorMsg(null);
    fetch('/__cogservatory/fixtures')
      .then((r) => (r.ok ? r.json() : { fixtures: [] }))
      .then((d: { fixtures?: FixtureMeta[] }) => setFixtures(d.fixtures ?? []))
      .catch(() => setFixtures([]));
  }, [open]);

  if (!open) return null;

  const isSimulated = state.provenance.mode === 'synthetic';
  const connectedRuntimes = Object.values(state.runtimes);

  const handleLiveConnect = async (e: React.FormEvent) => {
    e.preventDefault();
    setErrorMsg(null);
    setBusyId('live');
    try {
      await onConnectLiveObserver(observerInput);
      onClose();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : 'Failed to connect to local observer');
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="connect-dialog"
        role="dialog"
        aria-label="Browse Cogents and Devices"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="connect-head">
          <div>
            <div className="inspector-eyebrow">COGSERVATORY · DIRECTORY & CONNECTIONS</div>
            <h2 className="inspector-h2" style={{ marginTop: 3 }}>
              Browse Cogents & Devices
            </h2>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Close directory">
            <X size={16} />
          </button>
        </div>

        {/* Active Provenance Banner */}
        <div className={`provenance-banner mode-${state.provenance.mode}`}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            {state.provenance.mode === 'synthetic' ? (
              <Sparkles size={14} />
            ) : (
              <ShieldCheck size={14} />
            )}
            <strong>{state.provenance.label}</strong>
          </div>
          <span>{state.provenance.detail}</span>
        </div>

        <div className="inspector-tabs" style={{ paddingLeft: 18 }}>
          <button
            type="button"
            className={`inspector-tab ${tab === 'cogents' ? 'active' : ''}`}
            onClick={() => setTab('cogents')}
          >
            Cogents & Real Data Sources
          </button>
          <button
            type="button"
            className={`inspector-tab ${tab === 'devices' ? 'active' : ''}`}
            onClick={() => setTab('devices')}
          >
            Devices & Runtimes ({connectedRuntimes.length} active)
          </button>
        </div>

        <div className="connect-body">
          {errorMsg && (
            <div className="connect-error" role="alert">
              {errorMsg}
            </div>
          )}

          {tab === 'cogents' && (
            <>
              {/* Section 1: Real Data — Live Observer */}
              <div className="connect-section">
                <div className="connect-section-head">
                  <span className="inspector-label">
                    Real Data · Live Local Observer (tools/visualizer/server.py)
                  </span>
                  <span className="micro-tag mint">LIVE STREAM</span>
                </div>
                <form className="live-connect-form" onSubmit={handleLiveConnect}>
                  <input
                    className="live-input"
                    placeholder="Paste http://127.0.0.1:8088/#<bearer-token> launch URL…"
                    value={observerInput}
                    onChange={(e) => setObserverInput(e.target.value)}
                  />
                  <button
                    type="submit"
                    className="action-btn cyan"
                    disabled={busyId === 'live' || !observerInput.trim()}
                  >
                    <Radio size={13} />
                    {busyId === 'live' ? 'Connecting…' : 'Connect Live'}
                  </button>
                  {liveObserverUrl && (
                    <button
                      type="button"
                      className="action-btn"
                      onClick={() => {
                        onDisconnectLiveObserver();
                        setObserverInput('');
                      }}
                    >
                      <Unplug size={13} />
                      Disconnect
                    </button>
                  )}
                </form>
                <div className="connect-hint">
                  Start with <code>python3 tools/visualizer/server.py --trace /path/to/trace.json</code>{' '}
                  or <code>--records journal.jsonl</code>, then paste its private loopback URL here.
                </div>
              </div>

              {/* Section 2: Real Data — Frozen ABI Traces */}
              <div className="connect-section">
                <div className="connect-section-head">
                  <span className="inspector-label">Real Data · Recorded WAMR Trace Exports</span>
                  <button
                    type="button"
                    className="mini-pill-btn xray-on"
                    onClick={() => fileRef.current?.click()}
                  >
                    <Upload size={11} />
                    Import Local Trace JSON…
                  </button>
                  <input
                    ref={fileRef}
                    type="file"
                    accept=".json,application/json"
                    hidden
                    onChange={async (e) => {
                      const f = e.target.files?.[0];
                      e.target.value = '';
                      if (!f) return;
                      setErrorMsg(null);
                      try {
                        await onUploadTraceFile(f);
                        onClose();
                      } catch (err) {
                        setErrorMsg(err instanceof Error ? err.message : 'Failed to parse trace JSON');
                      }
                    }}
                  />
                </div>

                <div className="directory-grid">
                  {fixtures.map((fx) => (
                    <button
                      key={fx.id}
                      type="button"
                      className={`directory-card ${
                        state.provenance.sourcePath === fx.file ? 'active' : ''
                      }`}
                      disabled={!fx.available || busyId === fx.id}
                      onClick={async () => {
                        setErrorMsg(null);
                        setBusyId(fx.id);
                        try {
                          await onLoadRepoFixture(fx.id, fx.label, fx.file);
                          onClose();
                        } catch (err) {
                          setErrorMsg(err instanceof Error ? err.message : 'Failed to load fixture');
                        } finally {
                          setBusyId(null);
                        }
                      }}
                    >
                      <div className="directory-card-top">
                        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                          <FileJson size={14} style={{ color: '#87EFBC' }} />
                          <strong>{fx.label}</strong>
                        </span>
                        <span className="micro-tag mint">REAL WAMR</span>
                      </div>
                      <p className="directory-desc">{fx.description}</p>
                      <div className="directory-meta">
                        <code>{fx.file}</code>
                        <span>{(fx.sizeBytes / 1024).toFixed(1)} KB</span>
                      </div>
                    </button>
                  ))}
                </div>
              </div>

              {/* Section 3: Simulated Cogents */}
              <div className="connect-section">
                <div className="connect-section-head">
                  <span className="inspector-label">
                    Simulated Cogents · Interactive Architecture Sandboxes
                  </span>
                  <span className="micro-tag amber">SYNTHETIC</span>
                </div>
                <div className="directory-grid">
                  {COGENT_CATALOG.map((item) => {
                    const isCurrent =
                      state.provenance.mode === 'synthetic' &&
                      state.presence.cogentId === item.cogentId;
                    return (
                      <button
                        key={item.id}
                        type="button"
                        className={`directory-card ${isCurrent ? 'active' : ''}`}
                        onClick={() => {
                          onSelectCogent(item);
                          onClose();
                        }}
                      >
                        <div className="directory-card-top">
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                            <Cpu size={14} style={{ color: '#F5B77E' }} />
                            <strong>{item.name}</strong>
                          </span>
                          {isCurrent ? (
                            <span className="micro-tag mint">CONNECTED</span>
                          ) : (
                            <span className="micro-tag amber">SIMULATED</span>
                          )}
                        </div>
                        <p className="directory-desc">{item.description}</p>
                        <div className="directory-meta">
                          <code>{item.cogentId}</code>
                          <span>{item.runtimeCount} peered runtimes</span>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>
            </>
          )}

          {tab === 'devices' && (
            <>
              <div className="connect-section">
                <div className="connect-section-head">
                  <span className="inspector-label">
                    Connected Runtimes on Canvas ({connectedRuntimes.length})
                  </span>
                </div>
                <div className="device-dir-list">
                  {connectedRuntimes.map((rt) => (
                    <div key={rt.id} className="device-dir-row">
                      <div className="device-dir-info">
                        <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
                          <CheckCircle2
                            size={13}
                            style={{
                              color: rt.status === 'partitioned' ? '#FF6B7B' : '#87EFBC',
                            }}
                          />
                          <strong>{rt.label}</strong>
                          <span className="micro-tag">{rt.location}</span>
                          <span className="micro-tag violet">{rt.cogletIds.length} coglets</span>
                        </div>
                        <div className="device-dir-sub">
                          {rt.subtitle} · <code>{rt.unforgedNamespace}</code>
                        </div>
                      </div>
                      <div style={{ display: 'flex', gap: 6 }}>
                        <button
                          type="button"
                          className="mini-pill-btn"
                          onClick={() => {
                            onFocusRuntime(rt.id);
                            onClose();
                          }}
                        >
                          Focus
                        </button>
                        {isSimulated && connectedRuntimes.length > 1 && (
                          <button
                            type="button"
                            className="mini-pill-btn danger"
                            onClick={() => onDetachDevice(rt.id)}
                          >
                            <Unplug size={11} />
                            Detach
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              </div>

              <div className="connect-section">
                <div className="connect-section-head">
                  <span className="inspector-label">
                    Available Devices to Pair & Connect (Simulated Mesh)
                  </span>
                  {!isSimulated && (
                    <span className="micro-tag">Switch to a Simulated Cogent to pair</span>
                  )}
                </div>
                <div className="device-dir-list">
                  {ENROLLABLE_DEVICES.map((dev) => {
                    const alreadyConnected = Boolean(state.runtimes[dev.id]);
                    return (
                      <div key={dev.id} className="device-dir-row">
                        <div className="device-dir-info">
                          <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
                            <HardDrive size={13} style={{ color: '#63D2F5' }} />
                            <strong>{dev.label}</strong>
                            <span className="micro-tag">{dev.location}</span>
                            <code>{dev.nodeId}</code>
                          </div>
                          <div className="device-dir-sub">{dev.description}</div>
                        </div>
                        {alreadyConnected ? (
                          <span className="micro-tag mint">PAIRED</span>
                        ) : (
                          <button
                            type="button"
                            className="action-btn cyan"
                            style={{ padding: '5px 10px', flexShrink: 0 }}
                            disabled={!isSimulated}
                            onClick={() => onAttachDevice(dev)}
                          >
                            <Plus size={12} />
                            Connect
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
                <div className="connect-hint">
                  <Link2 size={11} style={{ verticalAlign: -2, marginRight: 5 }} />
                  Live hub device discovery over <code>ADR-0018</code> / <code>ADR-0047</code> local operator
                  sockets will populate real enrolled peers here automatically once operator manage-read lands.
                </div>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
