export type DeviceKind = 'mac' | 'phone' | 'dog' | 'hosted' | 'universe';

export type CogletKind =
  | 'router'
  | 'optimizer'
  | 'face'
  | 'app'
  | 'controller'
  | 'factory'
  | 'memory'
  | 'database';

export type EngineKind = 'WAMR' | 'Wasmtime' | 'Python';

export type CogletStatus = 'running' | 'paused' | 'faulted' | 'stopped';

export type FaceExpression =
  | 'idle'
  | 'listening'
  | 'thinking'
  | 'speaking'
  | 'happy'
  | 'concerned';

export type MessageChannel = 'frontend' | 'manage' | 'optimizer' | 'presence';

export type DeliveryState = 'delivered' | 'held' | 'rejected';

export interface FileEntry {
  path: string;
  section: 'code' | 'data' | 'logs' | 'out';
  content: string;
  sizeBytes: number;
  hostOwned?: boolean;
  modifiedAtStep?: number;
  isNew?: boolean;
}

export interface StepCommit {
  step: number;
  treeHash: string;
  parentHash: string;
  inputSummary: string;
  status: 'committed' | 'aborted';
  logicalTime: number;
  durationMs: number;
  stagedEffects: string[];
}

export interface PolicyPatch {
  generation: number;
  revision: string;
  baseRevision: string;
  ticketId: string | null;
  appliedBy: string;
  summary: string;
  filesChanged: string[];
  timestamp: string;
}

export interface LogEntry {
  time: string;
  level: 'debug' | 'info' | 'warn' | 'error';
  message: string;
  step?: number;
}

export interface HeldMessage {
  id: string;
  opName: string;
  summary: string;
  queuedAt: string;
  correlationId: string;
}

export interface CogletManifest {
  subscribes: string[];
  needs: string[];
  owns: string[];
  budgets: {
    computeUnits: number;
    memoryMb: number;
    timeMs: number;
    maxEvents: number;
  };
}

export interface CogletNode {
  id: string;
  runtimeId: string;
  label: string;
  role: string;
  kind: CogletKind;
  engine: EngineKind;
  status: CogletStatus;
  step: number;
  treeHash: string;
  policyHash: string;
  expression?: FaceExpression;
  manifest: CogletManifest;
  usage: {
    computePct: number;
    memoryMb: number;
    lastStepMs: number;
  };
  inboxCount: number;
  heldMessages: HeldMessage[];
  checkInCadenceSec: number;
  checkInRemainingSec: number;
  files: Record<string, FileEntry>;
  commits: StepCommit[];
  patches: PolicyPatch[];
  logs: LogEntry[];
}

export interface AdapterMount {
  id: string;
  runtimeId: string;
  mountPath: string;
  label: string;
  summary: string;
  events: string[];
  reads: string[];
  actions: string[];
  grantedCoglets: Record<string, string[]>;
  status: 'mounted' | 'degraded';
}

export interface RuntimeNode {
  id: string;
  label: string;
  subtitle: string;
  deviceKind: DeviceKind;
  location: string;
  runner: 'cogletd (hot path)' | 'cogletd + river exec (cold)';
  status: 'online' | 'partitioned';
  hubRouterId: string;
  hubOptimizerId: string;
  position: { x: number; y: number };
  unforgedNamespace: string;
  adapterIds: string[];
  cogletIds: string[];
}

export interface PeerLink {
  id: string;
  source: string;
  target: string;
  latencyMs: number;
  protocol: 'iroh/quic';
}

export interface PresenceState {
  known: boolean;
  cogentId: string;
  cogentName: string;
  owner: string;
  attention: string; // CogletId of attending router (implicitly present, excluded from limit)
  present: string[]; // Explicitly present coglet IDs (<= limit)
  limit: number;
  revision: number;
}

export type DataSourceMode = 'synthetic' | 'real-trace' | 'live-observer';

export interface DataProvenance {
  mode: DataSourceMode;
  label: string;
  detail: string;
  sourcePath?: string;
}

export interface MessageEvent {
  id: string;
  correlationId: string;
  stepIndex: number;
  timestamp: string;
  channel: MessageChannel;
  opName: string;
  fromId: string;
  toId: string;
  fromRuntime: string;
  toRuntime: string;
  summary: string;
  payload: Record<string, unknown>;
  deliveryState: DeliveryState;
}

export interface VisualTelemetry {
  macFaceExpression: FaceExpression;
  phoneFaceExpression: FaceExpression;
  voiceTranscript: string | null;
  voiceActive: boolean;
  blenderHasTorus: boolean;
  blenderStatus: string;
  dogAlert: string | null;
  dogPatrolZone: string;
  factoryTicketState:
    | 'idle'
    | 'queued'
    | 'building'
    | 'gate_running'
    | 'done';
  factoryTicketLabel: string | null;
  gridbotPos: { x: number; y: number };
  gridbotGoal: { x: number; y: number };
}

export interface ObservatoryState {
  provenance: DataProvenance;
  scenarioId: string;
  stepIndex: number;
  totalStepsOverride?: number;
  logicalTime: number;
  narrativeTitle: string;
  narrativeBody: string;
  presence: PresenceState;
  runtimes: Record<string, RuntimeNode>;
  adapters: Record<string, AdapterMount>;
  coglets: Record<string, CogletNode>;
  peerLinks: PeerLink[];
  messages: MessageEvent[];
  activeMessageIds: string[];
  telemetry: VisualTelemetry;
  toast: { id: number; text: string; tone: 'info' | 'warn' | 'error' } | null;
}

export type SelectionTarget =
  | { kind: 'coglet'; id: string }
  | { kind: 'runtime'; id: string }
  | { kind: 'adapter'; id: string }
  | { kind: 'presence' }
  | null;

export interface ScenarioStep {
  title: string;
  body: string;
  apply: (state: ObservatoryState, stepIndex: number) => void;
}

export interface ScenarioDefinition {
  id: string;
  title: string;
  shortTitle: string;
  subtitle: string;
  badge: string;
  steps: ScenarioStep[];
}
