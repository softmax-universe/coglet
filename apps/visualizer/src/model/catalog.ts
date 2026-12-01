import { createBaseState } from './topology';
import type {
  AdapterMount,
  CogletNode,
  DeviceKind,
  ObservatoryState,
  RuntimeNode,
} from './types';

export interface CogentCatalogItem {
  id: string;
  name: string;
  cogentId: string;
  owner: string;
  description: string;
  runtimeCount: number;
  mode: 'synthetic';
  build: () => ObservatoryState;
}

export interface EnrollableDevice {
  id: string;
  label: string;
  subtitle: string;
  deviceKind: DeviceKind;
  location: string;
  nodeId: string;
  runner: 'cogletd (hot path)' | 'cogletd + river exec (cold)';
  latencyMs: number;
  description: string;
  createRuntime: (position: { x: number; y: number }) => {
    runtime: RuntimeNode;
    adapters: Record<string, AdapterMount>;
    coglets: Record<string, CogletNode>;
  };
}

export const COGENT_CATALOG: CogentCatalogItem[] = [
  {
    id: 'baby-bear',
    name: 'Baby Bear',
    cogentId: 'cogent_01a2f',
    owner: 'daveey',
    description:
      'Household distributed Cogent across 5 peered runtimes: MacBook Pro, Softmax Cloud, iPhone 16 Pro, Robot Dog, and Softmax Universe.',
    runtimeCount: 5,
    mode: 'synthetic',
    build: () => createBaseState('make-torus'),
  },
  {
    id: 'studio-lab',
    name: 'Studio Lab',
    cogentId: 'cogent_09b4e',
    owner: 'daveey',
    description:
      'Focused workstation Cogent pairing MacBook Pro + Softmax Cloud compute pool + Softmax Universe simulation shard.',
    runtimeCount: 3,
    mode: 'synthetic',
    build: () => {
      const base = createBaseState('optimizer-loop');
      base.presence.cogentId = 'cogent_09b4e';
      base.presence.cogentName = 'Studio Lab';
      base.provenance.detail = 'Simulated Studio Lab Cogent (3 peered runtimes)';
      delete base.runtimes.phone;
      delete base.runtimes.dog;
      for (const id of Object.keys(base.coglets)) {
        if (id.startsWith('phone.') || id.startsWith('dog.')) delete base.coglets[id];
      }
      for (const id of Object.keys(base.adapters)) {
        if (id.startsWith('phone.') || id.startsWith('dog.')) delete base.adapters[id];
      }
      base.peerLinks = base.peerLinks.filter(
        (l) => base.runtimes[l.source] && base.runtimes[l.target],
      );
      base.runtimes.mac.position = { x: 80, y: 150 };
      base.runtimes.hosted.position = { x: 560, y: 120 };
      base.runtimes.universe.position = { x: 1040, y: 160 };
      base.narrativeTitle = 'Studio Lab Cogent Connected';
      base.narrativeBody =
        '3 peered runtimes active: MacBook Pro (Attending Hub), Softmax Cloud Factory/Memory, and Universe M2 shard.';
      return base;
    },
  },
];

function makeSimpleCoglet(
  id: string,
  runtimeId: string,
  label: string,
  role: string,
  kind: CogletNode['kind'],
): CogletNode {
  return {
    id,
    runtimeId,
    label,
    role,
    kind,
    engine: 'WAMR',
    status: 'running',
    step: 1,
    treeHash: '1a8c90f4b211',
    policyHash: 'p01a00c1',
    manifest: {
      subscribes: kind === 'router' ? ['presence.changed'] : ['runtime.timer'],
      needs: kind === 'router' ? ['deliver'] : ['status.report'],
      owns: [],
      budgets: { computeUnits: 300000, memoryMb: 48, timeMs: 25, maxEvents: 8 },
    },
    usage: { computePct: 14, memoryMb: 10.4, lastStepMs: 3.1 },
    inboxCount: 0,
    heldMessages: [],
    checkInCadenceSec: 180,
    checkInRemainingSec: 180,
    files: {
      'manifest.cbor': {
        path: 'manifest.cbor',
        section: 'code',
        hostOwned: true,
        sizeBytes: 240,
        content: `id: "${id}"\nabi: "coglet-v0"`,
      },
      'data/inbox.jsonl': {
        path: 'data/inbox.jsonl',
        section: 'data',
        sizeBytes: 96,
        content: `{"index":0,"sender":"runtime","event":"runtime.init"}`,
      },
      'logs/events.jsonl': {
        path: 'logs/events.jsonl',
        section: 'logs',
        sizeBytes: 88,
        content: `{"t":"now","level":"info","msg":"paired with cogent mesh"}`,
      },
    },
    commits: [
      {
        step: 1,
        treeHash: '1a8c90f4b211',
        parentHash: '000000000000',
        inputSummary: 'runtime.join (peered over iroh)',
        status: 'committed',
        logicalTime: 14210,
        durationMs: 3.1,
        stagedEffects: [],
      },
    ],
    patches: [],
    logs: [{ time: 'now', level: 'info', message: `Enrolled and peered on ${runtimeId}`, step: 1 }],
  };
}

export const ENROLLABLE_DEVICES: EnrollableDevice[] = [
  {
    id: 'home-mini',
    label: 'Home Mini',
    subtitle: 'LAN Home Automation & Cameras',
    deviceKind: 'hosted',
    location: 'Living Room · LAN',
    nodeId: 'iroh:8f41c09e…a312',
    runner: 'cogletd (hot path)',
    latencyMs: 3,
    description: 'Always-on local Mac Mini running HomeKit/LAN bridge and security camera coglets.',
    createRuntime: (position) => ({
      runtime: {
        id: 'home-mini',
        label: 'Home Mini',
        subtitle: 'LAN Home Services · Always-On Node',
        deviceKind: 'hosted',
        location: 'LAN · 3ms',
        runner: 'cogletd (hot path)',
        status: 'online',
        hubRouterId: 'home-mini.router',
        hubOptimizerId: 'home-mini.optimizer',
        position,
        unforgedNamespace: 'refs/namespaces/home-mini/refs/coglets/*',
        adapterIds: ['home-mini.adp.lan'],
        cogletIds: ['home-mini.router', 'home-mini.optimizer', 'home-mini.homekit', 'home-mini.cameras'],
      },
      adapters: {
        'home-mini.adp.lan': {
          id: 'home-mini.adp.lan',
          runtimeId: 'home-mini',
          mountPath: '/net/home-lan/',
          label: 'HomeKit & RTSP Bridge',
          summary: 'Local lights, thermostat, locks, and RTSP security camera triggers',
          events: ['home.motion', 'home.door_state'],
          reads: ['home.sensors'],
          actions: ['home.set_scene', 'home.lock_door'],
          grantedCoglets: {
            'home-mini.homekit': ['home.door_state', 'home.set_scene'],
            'home-mini.cameras': ['home.motion'],
          },
          status: 'mounted',
        },
      },
      coglets: {
        'home-mini.router': makeSimpleCoglet('home-mini.router', 'home-mini', 'Home Router', 'Local LAN Hub Router', 'router'),
        'home-mini.optimizer': makeSimpleCoglet('home-mini.optimizer', 'home-mini', 'Home Optimizer', 'Automation Latency Optimizer', 'optimizer'),
        'home-mini.homekit': makeSimpleCoglet('home-mini.homekit', 'home-mini', 'Home API', 'App Coglet · Lights, Climate & Locks', 'app'),
        'home-mini.cameras': makeSimpleCoglet('home-mini.cameras', 'home-mini', 'Cameras', 'App Coglet · RTSP Motion Watcher', 'app'),
      },
    }),
  },
  {
    id: 'ipad-studio',
    label: 'iPad Pro',
    subtitle: 'Mobile Canvas & Pencil Companion',
    deviceKind: 'phone',
    location: 'Studio · Wi-Fi',
    nodeId: 'iroh:3c12b74a…9e04',
    runner: 'cogletd (hot path)',
    latencyMs: 9,
    description: 'Embedded iPadOS runtime hosting Face + Apple Pencil sketch adapter.',
    createRuntime: (position) => ({
      runtime: {
        id: 'ipad-studio',
        label: 'iPad Pro',
        subtitle: 'iPadOS Embedded Pod · Sketch Companion',
        deviceKind: 'phone',
        location: 'Wi-Fi · 9ms',
        runner: 'cogletd (hot path)',
        status: 'online',
        hubRouterId: 'ipad-studio.router',
        hubOptimizerId: 'ipad-studio.optimizer',
        position,
        unforgedNamespace: 'refs/namespaces/ipad-pro/refs/coglets/*',
        adapterIds: ['ipad-studio.adp.pencil'],
        cogletIds: ['ipad-studio.router', 'ipad-studio.optimizer', 'ipad-studio.face'],
      },
      adapters: {
        'ipad-studio.adp.pencil': {
          id: 'ipad-studio.adp.pencil',
          runtimeId: 'ipad-studio',
          mountPath: '/net/pencil-canvas/',
          label: 'Pencil & Display',
          summary: 'Low-latency stylus strokes and companion Face overlay',
          events: ['pencil.stroke_end', 'speech.end'],
          reads: ['canvas.snapshot'],
          actions: ['expression.set_expression', 'canvas.annotate'],
          grantedCoglets: {
            'ipad-studio.face': ['pencil.stroke_end', 'speech.end', 'expression.set_expression'],
          },
          status: 'mounted',
        },
      },
      coglets: {
        'ipad-studio.router': makeSimpleCoglet('ipad-studio.router', 'ipad-studio', 'iPad Router', 'Mobile Peered Hub Router', 'router'),
        'ipad-studio.optimizer': makeSimpleCoglet('ipad-studio.optimizer', 'ipad-studio', 'iPad Optimizer', 'Battery & Thermal Optimizer', 'optimizer'),
        'ipad-studio.face': makeSimpleCoglet('ipad-studio.face', 'ipad-studio', 'iPad Face', 'FaceCoglet · Sketch & Voice Companion', 'face'),
      },
    }),
  },
  {
    id: 'gpu-worker',
    label: 'CAOS GPU Pod',
    subtitle: 'Dedicated World Sim & Gate Runner',
    deviceKind: 'universe',
    location: 'us-west-2 · GPU',
    nodeId: 'iroh:99e0d21c…44fa',
    runner: 'cogletd + river exec (cold)',
    latencyMs: 14,
    description: 'High-throughput unforged cold-path runner for parallel headless game & Blender replay gates.',
    createRuntime: (position) => ({
      runtime: {
        id: 'gpu-worker',
        label: 'CAOS GPU Pod',
        subtitle: 'Unforged Cold Runner · Parallel Gates',
        deviceKind: 'universe',
        location: 'GPU · 14ms',
        runner: 'cogletd + river exec (cold)',
        status: 'online',
        hubRouterId: 'gpu-worker.router',
        hubOptimizerId: 'gpu-worker.optimizer',
        position,
        unforgedNamespace: 'refs/namespaces/caos-gpu/refs/coglets/*',
        adapterIds: ['gpu-worker.adp.sim'],
        cogletIds: ['gpu-worker.router', 'gpu-worker.optimizer', 'gpu-worker.sim'],
      },
      adapters: {
        'gpu-worker.adp.sim': {
          id: 'gpu-worker.adp.sim',
          runtimeId: 'gpu-worker',
          mountPath: '/net/headless-sim/',
          label: 'Headless Sim Harness',
          summary: 'Runs deterministic Blender & M2 world replay gates on GPU workers',
          events: ['sim.gate_result'],
          reads: ['sim.metrics'],
          actions: ['sim.run_batch'],
          grantedCoglets: {
            'gpu-worker.sim': ['sim.gate_result', 'sim.run_batch'],
          },
          status: 'mounted',
        },
      },
      coglets: {
        'gpu-worker.router': makeSimpleCoglet('gpu-worker.router', 'gpu-worker', 'GPU Router', 'Peered Worker Hub Router', 'router'),
        'gpu-worker.optimizer': makeSimpleCoglet('gpu-worker.optimizer', 'gpu-worker', 'GPU Optimizer', 'Batch Throughput Optimizer', 'optimizer'),
        'gpu-worker.sim': makeSimpleCoglet('gpu-worker.sim', 'gpu-worker', 'Sim Runner', 'Factory Gate Evaluator Coglet', 'factory'),
      },
    }),
  },
];

export function attachDeviceToState(
  prev: ObservatoryState,
  device: EnrollableDevice,
): ObservatoryState {
  if (prev.runtimes[device.id]) return prev;
  const next = structuredClone(prev);
  const existing = Object.values(next.runtimes);
  const maxY = existing.length ? Math.max(...existing.map((r) => r.position.y)) : 120;
  const pos = { x: 520, y: maxY + 320 };
  const built = device.createRuntime(pos);

  next.runtimes[device.id] = built.runtime;
  Object.assign(next.adapters, built.adapters);
  Object.assign(next.coglets, built.coglets);

  // Peer with existing hosted or mac runtime
  const peerTarget = next.runtimes.hosted ? 'hosted' : existing[0]?.id;
  if (peerTarget) {
    next.peerLinks.push({
      id: `peer-${peerTarget}-${device.id}`,
      source: peerTarget,
      target: device.id,
      latencyMs: device.latencyMs,
      protocol: 'iroh/quic',
    });
  }
  next.toast = {
    id: Date.now(),
    text: `Connected ${device.label} (${device.nodeId}) to ${next.presence.cogentName}'s peered mesh.`,
    tone: 'info',
  };
  return next;
}

export function detachDeviceFromState(
  prev: ObservatoryState,
  runtimeId: string,
): ObservatoryState {
  const rt = prev.runtimes[runtimeId];
  if (!rt) return prev;
  if (Object.keys(prev.runtimes).length <= 1) return prev;
  const next = structuredClone(prev);
  delete next.runtimes[runtimeId];
  for (const cid of rt.cogletIds) {
    delete next.coglets[cid];
    next.presence.present = next.presence.present.filter((id) => id !== cid);
  }
  for (const aid of rt.adapterIds) {
    delete next.adapters[aid];
  }
  next.peerLinks = next.peerLinks.filter(
    (l) => l.source !== runtimeId && l.target !== runtimeId,
  );
  next.toast = {
    id: Date.now(),
    text: `Disconnected ${rt.label} from workspace view.`,
    tone: 'info',
  };
  return next;
}
