import type {
  DeliveryState,
  MessageChannel,
  ObservatoryState,
  ScenarioDefinition,
} from './types';

function hashStep(seed: string): string {
  let h = 2166136261;
  for (let i = 0; i < seed.length; i++) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  const partA = (h >>> 0).toString(16).padStart(8, '0');
  const partB = ((h * 2654435761) >>> 0).toString(16).padStart(4, '0').slice(0, 4);
  return `${partA}${partB}`;
}

export function formatSimTime(logicalTime: number): string {
  const offset = Math.max(0, logicalTime - 14200);
  const secs = Math.floor(offset / 10);
  const tenths = offset % 10;
  const mm = String(30 + Math.floor(secs / 60)).padStart(2, '0');
  const ss = String(secs % 60).padStart(2, '0');
  return `10:${mm}:${ss}.${tenths}40`;
}

export function stepCoglet(
  state: ObservatoryState,
  cogletId: string,
  opts: {
    inputSummary: string;
    stagedEffects?: string[];
    logMessage?: string;
    logLevel?: 'debug' | 'info' | 'warn' | 'error';
    durationMs?: number;
    status?: 'committed' | 'aborted';
    inboxLine?: Record<string, unknown>;
    writeFile?: {
      path: string;
      section: 'code' | 'data' | 'logs' | 'out';
      content: string;
      hostOwned?: boolean;
      isNew?: boolean;
    };
  },
): void {
  const c = state.coglets[cogletId];
  if (!c) return;
  const nextStep = c.step + 1;
  const parentHash = c.treeHash;
  const newHash = hashStep(`${cogletId}:${nextStep}:${opts.inputSummary}`);
  state.logicalTime += 3;
  const timeStr = formatSimTime(state.logicalTime);

  c.step = nextStep;
  c.treeHash = newHash;
  c.usage.lastStepMs = opts.durationMs ?? Number((2.5 + (nextStep % 9) * 0.9).toFixed(1));
  c.usage.computePct = Math.min(92, Math.max(10, c.usage.computePct + ((nextStep % 5) - 2) * 4));

  c.commits.unshift({
    step: nextStep,
    treeHash: newHash,
    parentHash,
    inputSummary: opts.inputSummary,
    status: opts.status ?? 'committed',
    logicalTime: state.logicalTime,
    durationMs: c.usage.lastStepMs,
    stagedEffects: opts.stagedEffects ?? [],
  });
  if (c.commits.length > 14) c.commits.pop();

  if (opts.inboxLine) {
    c.inboxCount += 1;
    const inboxFile = c.files['data/inbox.jsonl'];
    const line = JSON.stringify({ index: c.inboxCount, ...opts.inboxLine });
    if (inboxFile) {
      inboxFile.content = `${inboxFile.content}\n${line}`;
      inboxFile.sizeBytes = inboxFile.content.length;
      inboxFile.modifiedAtStep = state.stepIndex;
    }
  }

  if (opts.logMessage) {
    const level = opts.logLevel ?? 'info';
    c.logs.unshift({
      time: timeStr,
      level,
      message: opts.logMessage,
      step: nextStep,
    });
    if (c.logs.length > 20) c.logs.pop();
    const logFile = c.files['logs/events.jsonl'];
    if (logFile) {
      logFile.content = `${logFile.content}\n${JSON.stringify({ t: timeStr, level, msg: opts.logMessage })}`;
      logFile.sizeBytes = logFile.content.length;
      logFile.modifiedAtStep = state.stepIndex;
    }
  }

  if (opts.stagedEffects && opts.stagedEffects.length > 0) {
    c.files['out/actions/staged.cbor'] = {
      path: 'out/actions/staged.cbor',
      section: 'out',
      sizeBytes: 140,
      content: `# Atomic effects staged on step #${nextStep}\n${opts.stagedEffects.map((e) => `- ${e}`).join('\n')}`,
      modifiedAtStep: state.stepIndex,
      isNew: true,
    };
  }

  if (opts.writeFile) {
    c.files[opts.writeFile.path] = {
      path: opts.writeFile.path,
      section: opts.writeFile.section,
      content: opts.writeFile.content,
      sizeBytes: opts.writeFile.content.length,
      hostOwned: opts.writeFile.hostOwned,
      modifiedAtStep: state.stepIndex,
      isNew: opts.writeFile.isNew,
    };
  }
}

export function emitMessage(
  state: ObservatoryState,
  opts: {
    correlationId: string;
    channel: MessageChannel;
    opName: string;
    fromId: string;
    toId: string;
    summary: string;
    payload?: Record<string, unknown>;
    deliveryState?: DeliveryState;
  },
): string {
  const fromCog = state.coglets[opts.fromId];
  const toCog = state.coglets[opts.toId];
  const fromRuntime = fromCog?.runtimeId ?? opts.fromId.split('.')[0];
  const toRuntime = toCog?.runtimeId ?? opts.toId.split('.')[0];
  const id = `msg_${state.messages.length + 1}_${state.stepIndex}`;
  const msg = {
    id,
    correlationId: opts.correlationId,
    stepIndex: state.stepIndex,
    timestamp: formatSimTime(state.logicalTime),
    channel: opts.channel,
    opName: opts.opName,
    fromId: opts.fromId,
    toId: opts.toId,
    fromRuntime,
    toRuntime,
    summary: opts.summary,
    payload: opts.payload ?? {},
    deliveryState: opts.deliveryState ?? 'delivered',
  };
  state.messages.unshift(msg);
  state.activeMessageIds.push(id);
  return id;
}

export const SCENARIOS: ScenarioDefinition[] = [
  {
    id: 'make-torus',
    title: '“Make me a torus” — End-to-End Learning Loop',
    shortTitle: 'Make me a torus',
    subtitle:
      'Canonical Cogent flow: voice utterance → Face → Blender needs_help → Memory miss → Factory ticket → replay gate → policy patch merge.',
    badge: 'LEARNING LOOP',
    steps: [
      {
        title: '1 · User speaks “Make me a torus”',
        body: 'MacBook Softmax Audio adapter (/net/softmax-audio/) fires speech.end. Because mac.face is Present, the fast loop wakes immediately with zero check-in hold.',
        apply: (state) => {
          state.telemetry.macFaceExpression = 'listening';
          state.telemetry.voiceActive = true;
          state.telemetry.voiceTranscript = '“Make me a torus”';
          state.coglets['mac.face'].expression = 'listening';
          stepCoglet(state, 'mac.face', {
            inputSummary: 'speech.end ("Make me a torus")',
            stagedEffects: ['expression.set_expression(thinking)', 'intent.request -> mac.blender'],
            logMessage: 'Voice utterance captured · active window is Blender 4.3',
            inboxLine: { sender: 'mac.adp.audio', event: 'speech.end', text: 'Make me a torus' },
            writeFile: {
              path: 'data/conversation.json',
              section: 'data',
              content: JSON.stringify(
                { activeApp: 'Blender 4.3', lastIntent: 'Make me a torus', expression: 'listening' },
                null,
                2,
              ),
            },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'intent.request',
            fromId: 'mac.face',
            toId: 'mac.blender',
            summary: 'UserIntent("Make me a torus") via in-process mac.router',
            payload: { intent: 'int_901', text: 'Make me a torus', app: 'Blender 4.3' },
          });
        },
      },
      {
        title: '2 · Blender Coglet checks /code/skills & reports needs_help',
        body: 'mac.blender inspects its skill library (cube, uv_sphere, bevel_edge). No torus skill exists, so it commits a step staging intent.report(needs_help) back to Face.',
        apply: (state) => {
          state.telemetry.macFaceExpression = 'thinking';
          state.telemetry.voiceActive = false;
          state.telemetry.blenderStatus = 'Missing skill: torus primitive';
          state.coglets['mac.face'].expression = 'thinking';
          stepCoglet(state, 'mac.blender', {
            inputSummary: 'intent.request ("Make me a torus")',
            stagedEffects: ['intent.report(needs_help) -> mac.face'],
            logMessage: 'Skill lookup miss for "torus" in /code/skills/index.json',
            logLevel: 'warn',
            inboxLine: { sender: 'mac.face', event: 'intent.request', text: 'Make me a torus' },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'intent.report',
            fromId: 'mac.blender',
            toId: 'mac.face',
            summary: 'IntentReport(state="needs_help", question="No torus skill")',
            payload: { state: 'needs_help', missingSkill: 'torus.wasm' },
          });
        },
      },
      {
        title: '3 · Face asks user & sends FeatureRequest to Attending Router',
        body: 'mac.face captures the user’s short demonstration and sends a FeatureRequest with immutable ContextRefs (never raw private bytes) to mac.router.',
        apply: (state) => {
          state.telemetry.macFaceExpression = 'speaking';
          state.telemetry.voiceTranscript = '“I don’t know torus yet — filing a build request.”';
          state.coglets['mac.face'].expression = 'speaking';
          stepCoglet(state, 'mac.face', {
            inputSummary: 'intent.report (needs_help)',
            stagedEffects: ['speech.speak_chunk', 'feature.request -> mac.router'],
            logMessage: 'Filed FeatureRequest req_torus_42 with attending router',
            inboxLine: { sender: 'mac.blender', event: 'intent.report', state: 'needs_help' },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'feature.request',
            fromId: 'mac.face',
            toId: 'mac.router',
            summary: 'FeatureRequest(coglet="mac.blender", text="Create a torus mesh")',
            payload: { request: 'req_torus_42', coglet: 'mac.blender', contextRefs: ['transcript:901'] },
          });
        },
      },
      {
        title: '4 · Attending Router queries Cloud Memory over peered iroh link',
        body: 'mac.router checks whether Baby Bear already knows how to build a torus by sending memory.query across the peered router mesh to hosted.memory. Answers carrying correlation_id are never held even though hosted.memory is absent.',
        apply: (state) => {
          state.telemetry.macFaceExpression = 'thinking';
          state.coglets['mac.face'].expression = 'thinking';
          stepCoglet(state, 'mac.router', {
            inputSummary: 'feature.request (req_torus_42)',
            stagedEffects: ['memory.query -> hosted.memory'],
            logMessage: 'Checking shared Memory for existing Blender torus skill',
            inboxLine: { sender: 'mac.face', event: 'feature.request', request: 'req_torus_42' },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'memory.query',
            fromId: 'mac.router',
            toId: 'hosted.memory',
            summary: 'MemoryQuery(tags=["blender","skill"], text="torus")',
            payload: { tags: ['blender', 'skill'], text: 'torus', limit: 8 },
          });
        },
      },
      {
        title: '5 · Memory returns 0 matches — Router files Factory ticket',
        body: 'hosted.memory returns an empty MemoryResult immediately (never held because it answers the attention’s call). mac.router submits ticket.submit to hosted.factory.',
        apply: (state) => {
          stepCoglet(state, 'hosted.memory', {
            inputSummary: 'memory.query (blender, torus)',
            stagedEffects: ['memory.result (0 hits) -> mac.router'],
            logMessage: 'Query "torus" returned 0 matching records',
            inboxLine: { sender: 'mac.router', event: 'memory.query', text: 'torus' },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'memory.result',
            fromId: 'hosted.memory',
            toId: 'mac.router',
            summary: 'MemoryResult(records=[], truncated=false)',
            payload: { records: [], truncated: false },
          });
          stepCoglet(state, 'mac.router', {
            inputSummary: 'memory.result (empty)',
            stagedEffects: ['ticket.submit(tkt_0842) -> hosted.factory', 'feature.update(building) -> mac.face'],
            logMessage: 'Memory miss · filing ticket tkt_0842 targeting mac.blender',
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'optimizer',
            opName: 'ticket.submit',
            fromId: 'mac.router',
            toId: 'hosted.factory',
            summary: 'TicketSubmit(tkt_0842: add torus.wasm to mac.blender)',
            payload: {
              ticket_id: 'tkt_0842',
              target: 'mac.blender',
              gates: ['journal_replay', 'blender_sim'],
            },
          });
        },
      },
      {
        title: '6 · Factory dispatches CAOS worker & runs replay gates',
        body: 'hosted.factory admits tkt_0842, emits worker.dispatch through /net/worker-control/, builds torus.wasm, and verifies determinism via unforged river exec.',
        apply: (state) => {
          state.telemetry.factoryTicketState = 'gate_running';
          state.telemetry.factoryTicketLabel = 'tkt_0842 · gate_running (journal_replay)';
          state.telemetry.gridbotPos = { x: 3, y: 2 };
          stepCoglet(state, 'hosted.factory', {
            inputSummary: 'ticket.submit (tkt_0842) + worker.progress',
            stagedEffects: ['worker.dispatch(job_torus)', 'ticket.update(gate_running) -> mac.router'],
            logMessage: 'Dispatched CAOS worker · running journal_replay + blender_sim gates',
            inboxLine: { sender: 'mac.router', event: 'ticket.submit', ticket_id: 'tkt_0842' },
            writeFile: {
              path: 'data/tickets.json',
              section: 'data',
              content: JSON.stringify(
                {
                  active: [{ id: 'tkt_0842', target: 'mac.blender', state: 'gate_running', spentUsd: 0.03 }],
                  completed: 19,
                },
                null,
                2,
              ),
            },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'optimizer',
            opName: 'ticket.update',
            fromId: 'hosted.factory',
            toId: 'mac.router',
            summary: 'TicketUpdate(tkt_0842, state="gate_running")',
            payload: { ticket_id: 'tkt_0842', state: 'gate_running', gate: 'journal_replay' },
          });
        },
      },
      {
        title: '7 · Gates pass — Factory returns signed Candidate tree',
        body: 'All replay & Blender simulator gates pass. Factory does NOT patch mac.blender itself—it returns a signed Candidate policy tree hash to mac.router.',
        apply: (state) => {
          state.telemetry.factoryTicketState = 'done';
          state.telemetry.factoryTicketLabel = 'tkt_0842 · Candidate p21f40e9 signed';
          stepCoglet(state, 'hosted.factory', {
            inputSummary: 'worker.done (status="done", gates=PASS)',
            stagedEffects: ['ticket.result(Candidate p21f40e9) -> mac.router'],
            logMessage: 'tkt_0842 PASSED all gates · returning Candidate p21f40e9',
            inboxLine: { sender: 'hosted.adp.worker', event: 'worker.done', status: 'done' },
            writeFile: {
              path: 'data/tickets.json',
              section: 'data',
              content: JSON.stringify(
                {
                  active: [],
                  completed: 20,
                  lastCandidate: { ticket: 'tkt_0842', revision: 'p21f40e9', gates: 'PASS' },
                },
                null,
                2,
              ),
            },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'optimizer',
            opName: 'ticket.result',
            fromId: 'hosted.factory',
            toId: 'mac.router',
            summary: 'TicketResult(tkt_0842, state="done", candidate="p21f40e9")',
            payload: { ticket_id: 'tkt_0842', revision: 'p21f40e9', gates: { journal_replay: 'pass' } },
          });
        },
      },
      {
        title: '8 · Router merges Candidate via Manage Port into Blender’s policy ref',
        body: 'mac.router sends a manage-port patch (blue channel) merging code/skills/torus.wasm into mac.blender’s policy ref between steps, and stores the new skill note in hosted.memory.',
        apply: (state) => {
          const blender = state.coglets['mac.blender'];
          const prevPolicy = blender.policyHash;
          blender.policyHash = 'p21f40e9';
          blender.patches.unshift({
            generation: 3,
            revision: 'p21f40e9',
            baseRevision: prevPolicy,
            ticketId: 'tkt_0842',
            appliedBy: 'mac.router',
            summary: 'Added torus.wasm primitive builder skill (verified by blender_sim)',
            filesChanged: ['code/skills/torus.wasm', 'code/skills/index.json'],
            timestamp: formatSimTime(state.logicalTime),
          });
          state.telemetry.blenderStatus = 'Policy patched · 4 skills loaded (+torus.wasm)';
          stepCoglet(state, 'mac.blender', {
            inputSummary: 'manage.patch (merge policy ref p21f40e9)',
            stagedEffects: [],
            logMessage: 'Merged policy patch gen=3 (+code/skills/torus.wasm)',
            writeFile: {
              path: 'code/skills/torus.wasm',
              section: 'code',
              hostOwned: true,
              isNew: true,
              content: `;; Signed skill module from tkt_0842\n;; op: blender.primitive_torus(major_r=1.0, minor_r=0.35, segs=48)\n;; deterministic · verified on blender_sim`,
            },
          });
          blender.files['code/skills/index.json'] = {
            path: 'code/skills/index.json',
            section: 'code',
            hostOwned: true,
            sizeBytes: 168,
            modifiedAtStep: state.stepIndex,
            content: JSON.stringify(
              { skills: ['cube.wasm', 'uv_sphere.wasm', 'bevel_edge.wasm', 'torus.wasm'] },
              null,
              2,
            ),
          };
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'manage',
            opName: 'manage.patch',
            fromId: 'mac.router',
            toId: 'mac.blender',
            summary: 'Patch(gen=3, rev="p21f40e9", +code/skills/torus.wasm)',
            payload: { generation: 3, revision: 'p21f40e9', files: ['code/skills/torus.wasm'] },
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'memory.write',
            fromId: 'mac.router',
            toId: 'hosted.memory',
            summary: 'MemoryWrite("Blender coglet learned torus.wasm via tkt_0842")',
            payload: { tags: ['blender', 'skill', 'torus'] },
          });
        },
      },
      {
        title: '9 · Blender creates the torus & Face celebrates',
        body: 'mac.blender executes torus.wasm through /net/blender-bridge/, commits the new scene cache, and reports done. mac.face updates to happy and speaks aloud: “Done — your torus is ready!”',
        apply: (state) => {
          state.telemetry.blenderHasTorus = true;
          state.telemetry.blenderStatus = 'Active mesh: Torus_001 (48×24)';
          state.telemetry.macFaceExpression = 'happy';
          state.telemetry.voiceTranscript = '“I learned torus — your mesh is in Blender!”';
          state.coglets['mac.face'].expression = 'happy';
          state.telemetry.gridbotPos = { x: 4, y: 2 };
          stepCoglet(state, 'mac.blender', {
            inputSummary: 'intent.replay ("Make me a torus")',
            stagedEffects: ['blender.exec_skill(torus.wasm)', 'intent.report(done) -> mac.face'],
            logMessage: 'Created Torus_001 via /net/blender-bridge/ · reported done',
            writeFile: {
              path: 'data/scene_cache.json',
              section: 'data',
              content: JSON.stringify(
                { objects: ['Camera', 'Light', 'StudioFloor', 'Torus_001'], activeMesh: 'Torus_001' },
                null,
                2,
              ),
            },
          });
          stepCoglet(state, 'mac.face', {
            inputSummary: 'feature.update(shipped) + intent.report(done)',
            stagedEffects: ['expression.set_expression(happy)', 'speech.speak_chunk'],
            logMessage: 'Announced completed torus to user',
          });
          emitMessage(state, {
            correlationId: 'cor_torus_01',
            channel: 'frontend',
            opName: 'intent.report',
            fromId: 'mac.blender',
            toId: 'mac.face',
            summary: 'IntentReport(state="done", summary="Created Torus_001")',
            payload: { state: 'done', object: 'Torus_001' },
          });
        },
      },
    ],
  },
  {
    id: 'presence-handoff',
    title: 'Presence Handoff & Absent Check-In Holds',
    shortTitle: 'Presence handoff',
    subtitle:
      'Demonstrates ADR-0036: absent Robot Dog buffers unsolicited reports in router holds, fires urgent presence.request, and receives immediate attention.',
    badge: 'ADR-0036',
    steps: [
      {
        title: '1 · Absent Robot Dog buffers routine telemetry in router hold',
        body: 'dog.perception is running autonomously (absent). When it emits an unsolicited hallway report toward the attention, dog.router holds it instead of interrupting Mac’s fast loop.',
        apply: (state) => {
          const perc = state.coglets['dog.perception'];
          perc.heldMessages.push({
            id: 'held_003',
            opName: 'patrol.motion_blip',
            summary: 'Thermal signature near side patio door (low confidence)',
            queuedAt: formatSimTime(state.logicalTime),
            correlationId: 'cor_dog_patrol',
          });
          perc.checkInRemainingSec = 38;
          stepCoglet(state, 'dog.perception', {
            inputSummary: 'cam.frame_summary (patio blip)',
            stagedEffects: ['patrol.motion_blip (HELD by router)'],
            logMessage: 'Unsolicited report held by dog.router (2/64 in hold buffer)',
          });
          emitMessage(state, {
            correlationId: 'cor_dog_patrol',
            channel: 'presence',
            opName: 'patrol.motion_blip',
            fromId: 'dog.perception',
            toId: 'mac.router',
            summary: 'Held by router until check-in (dog.perception is absent)',
            deliveryState: 'held',
            payload: { holdDepth: 2, holdLimit: 64 },
          });
        },
      },
      {
        title: '2 · High-confidence anomaly triggers presence.request',
        body: 'LiDAR confirms an open side gate with an unknown package. dog.perception fires presence.request(urgency="high")—rate-limited to 1/min, delivered immediately to the attending router.',
        apply: (state) => {
          state.telemetry.dogAlert = 'ANOMALY · Side gate ajar + parcel detected';
          state.telemetry.dogPatrolZone = 'Patio Door · Holding position';
          stepCoglet(state, 'dog.perception', {
            inputSummary: 'lidar.anomaly (gate_open, conf=0.96)',
            stagedEffects: ['presence.request(urgency="high") -> mac.router', 'cam.capture_clip'],
            logMessage: 'High urgency anomaly! Sent presence.request to mac.router',
            logLevel: 'warn',
          });
          emitMessage(state, {
            correlationId: 'cor_dog_alert',
            channel: 'presence',
            opName: 'presence.request',
            fromId: 'dog.perception',
            toId: 'mac.router',
            summary: 'PresenceRequest(urgency="high", reason="Side gate open + parcel")',
            payload: { urgency: 'high', reason: 'Side gate open + parcel detected' },
          });
        },
      },
      {
        title: '3 · Attending Router runs presence.set & broadcasts presence.changed',
        body: 'mac.router shifts presence from mac.blender to dog.perception & dog.motion (rev 13, 3/4 slots). No grants change and Blender keeps running untouched.',
        apply: (state) => {
          state.presence.present = ['mac.face', 'dog.perception', 'dog.motion'];
          state.presence.revision += 1;
          state.telemetry.macFaceExpression = 'concerned';
          state.telemetry.voiceTranscript = '“Robot Dog spotted the side gate open — checking live feed.”';
          state.coglets['mac.face'].expression = 'concerned';
          stepCoglet(state, 'mac.router', {
            inputSummary: 'presence.request (dog.perception)',
            stagedEffects: [
              'presence.set(+dog.perception, +dog.motion, -mac.blender)',
              'presence.changed(rev=13) -> *',
            ],
            logMessage: 'Presence rev 13: added dog.perception & dog.motion (3/4)',
            writeFile: {
              path: 'data/presence.json',
              section: 'data',
              content: JSON.stringify(
                {
                  attention: 'mac.router',
                  present: state.presence.present,
                  limit: 4,
                  revision: state.presence.revision,
                },
                null,
                2,
              ),
            },
          });
          emitMessage(state, {
            correlationId: 'cor_dog_alert',
            channel: 'presence',
            opName: 'presence.changed',
            fromId: 'mac.router',
            toId: 'dog.perception',
            summary: 'PresenceChanged(rev=13, +dog.perception, +dog.motion, -mac.blender)',
            payload: { revision: state.presence.revision, present: state.presence.present },
          });
        },
      },
      {
        title: '4 · Held buffer drains immediately via presence.check_in',
        body: 'Because dog.perception entered presence, its 2 held reports flush in order to mac.router, and subsequent camera frames arrive in the fast loop.',
        apply: (state) => {
          const perc = state.coglets['dog.perception'];
          const count = perc.heldMessages.length;
          perc.heldMessages = [];
          stepCoglet(state, 'dog.router', {
            inputSummary: 'presence.changed (dog.perception entered)',
            stagedEffects: [`presence.check_in(flushed=${count}) -> mac.router`],
            logMessage: `Flushed ${count} held messages to attending router`,
          });
          emitMessage(state, {
            correlationId: 'cor_dog_alert',
            channel: 'presence',
            opName: 'presence.check_in',
            fromId: 'dog.router',
            toId: 'mac.router',
            summary: `CheckIn(coglet="dog.perception", held=${count}, dropped=0)`,
            payload: { coglet: 'dog.perception', heldCount: count, dropped: 0 },
          });
        },
      },
      {
        title: '5 · Issue resolved — Presence returns to Mac workspace',
        body: 'Owner confirms parcel delivery via Mac Face. mac.router releases dog.perception & dog.motion back to autonomous patrol and restores presence on mac.blender.',
        apply: (state) => {
          state.presence.present = ['mac.face', 'mac.blender'];
          state.presence.revision += 1;
          state.telemetry.dogAlert = null;
          state.telemetry.dogPatrolZone = 'Hallway North · Autonomous';
          state.telemetry.macFaceExpression = 'happy';
          state.telemetry.voiceTranscript = '“Parcel confirmed — Robot Dog back to autonomous patrol.”';
          state.coglets['mac.face'].expression = 'happy';
          stepCoglet(state, 'mac.router', {
            inputSummary: 'owner.confirm -> presence.set',
            stagedEffects: ['presence.changed(rev=14)'],
            logMessage: 'Restored presence to [mac.face, mac.blender]',
          });
          emitMessage(state, {
            correlationId: 'cor_dog_alert',
            channel: 'presence',
            opName: 'presence.changed',
            fromId: 'mac.router',
            toId: 'dog.router',
            summary: 'PresenceChanged(rev=14, present=[mac.face, mac.blender])',
            payload: { revision: state.presence.revision, present: state.presence.present },
          });
        },
      },
    ],
  },
  {
    id: 'optimizer-loop',
    title: 'Hub Optimizer Self-Improvement Loop',
    shortTitle: 'Optimizer patch loop',
    subtitle:
      'Every hub pairs a Router with an Optimizer. Watch mac.optimizer tail Router logs via the Manage Port, file a Factory ticket, and patch its own hub’s Router.',
    badge: 'MANAGE PORT',
    steps: [
      {
        title: '1 · Mac Optimizer tails Router logs over Manage Port',
        body: 'mac.optimizer calls tail_log and read_state on mac.router through the runtime-served manage port (cyan channel), spotting 38ms tail spikes when concurrent voice partials arrive.',
        apply: (state) => {
          stepCoglet(state, 'mac.optimizer', {
            inputSummary: 'manage.tail_log (mac.router window)',
            stagedEffects: ['manage.read_state(mac.router/data/metrics)'],
            logMessage: 'Detected p95 routing spike (38.2ms > 20ms target) on speech.partial bursts',
            logLevel: 'warn',
            writeFile: {
              path: 'data/latency_window.json',
              section: 'data',
              content: JSON.stringify(
                { target: 'mac.router', p50_ms: 5.1, p95_ms: 38.2, alert: 'speech_burst_contention' },
                null,
                2,
              ),
            },
          });
          emitMessage(state, {
            correlationId: 'cor_opt_09',
            channel: 'manage',
            opName: 'manage.tail_log',
            fromId: 'mac.optimizer',
            toId: 'mac.router',
            summary: 'TailLog + ReadState on mac.router (manage port)',
            payload: { p95_ms: 38.2, target_ms: 20 },
          });
        },
      },
      {
        title: '2 · Optimizer files ticket.submit to Cloud Factory',
        body: 'mac.optimizer crafts a bounded Ticket targeting mac.router’s routes.toml with acceptance criterion “p95 < 12ms under 16-event voice burst” and dispatches to hosted.factory.',
        apply: (state) => {
          state.telemetry.factoryTicketState = 'building';
          state.telemetry.factoryTicketLabel = 'tkt_0843 · optimizing mac.router policy';
          stepCoglet(state, 'mac.optimizer', {
            inputSummary: 'analysis complete -> file ticket',
            stagedEffects: ['ticket.submit(tkt_0843) -> hosted.factory'],
            logMessage: 'Filed ticket tkt_0843 for mac.router batch coalescing',
          });
          emitMessage(state, {
            correlationId: 'cor_opt_09',
            channel: 'optimizer',
            opName: 'ticket.submit',
            fromId: 'mac.optimizer',
            toId: 'hosted.factory',
            summary: 'TicketSubmit(tkt_0843: coalesce speech.partial in mac.router)',
            payload: { ticket_id: 'tkt_0843', target: 'mac.router', budget_usd: 0.25 },
          });
        },
      },
      {
        title: '3 · Factory qualifies patch with unforged journal_replay',
        body: 'hosted.factory replays 500 historical router steps via river exec to prove zero routing regressions and p95 latency down to 7.4ms, then returns Candidate p02c11f4.',
        apply: (state) => {
          state.telemetry.factoryTicketState = 'done';
          state.telemetry.factoryTicketLabel = 'tkt_0843 · p95 38.2ms → 7.4ms PASS';
          stepCoglet(state, 'hosted.factory', {
            inputSummary: 'worker.done (tkt_0843 journal_replay PASS)',
            stagedEffects: ['ticket.result(Candidate p02c11f4) -> mac.optimizer'],
            logMessage: 'Verified p95=7.4ms across 500 replayed steps · signed Candidate p02c11f4',
          });
          emitMessage(state, {
            correlationId: 'cor_opt_09',
            channel: 'optimizer',
            opName: 'ticket.result',
            fromId: 'hosted.factory',
            toId: 'mac.optimizer',
            summary: 'TicketResult(tkt_0843, done, candidate="p02c11f4")',
            payload: { candidate: 'p02c11f4', p95_before: 38.2, p95_after: 7.4 },
          });
        },
      },
      {
        title: '4 · Optimizer patches mac.router & records win in Memory',
        body: 'mac.optimizer merges Candidate p02c11f4 onto mac.router’s policy ref via the manage port—swapping router behavior cleanly between steps with zero downtime.',
        apply: (state) => {
          const router = state.coglets['mac.router'];
          const prev = router.policyHash;
          router.policyHash = 'p02c11f4';
          router.usage.lastStepMs = 2.9;
          router.patches.unshift({
            generation: 4,
            revision: 'p02c11f4',
            baseRevision: prev,
            ticketId: 'tkt_0843',
            appliedBy: 'mac.optimizer',
            summary: 'Coalesce rapid speech.partial bursts (p95 38.2ms → 7.4ms)',
            filesChanged: ['code/policy/routes.toml'],
            timestamp: formatSimTime(state.logicalTime),
          });
          stepCoglet(state, 'mac.router', {
            inputSummary: 'manage.patch (policy p02c11f4)',
            stagedEffects: [],
            durationMs: 2.9,
            logMessage: 'Hot-merged policy gen=4 from mac.optimizer (p95 now 7.4ms)',
            writeFile: {
              path: 'code/policy/routes.toml',
              section: 'code',
              hostOwned: true,
              content: `[routing]\nfast_loop_budget_ms = 120\ncoalesce_speech_partials = true\nabsent_checkin_sec = 180\n\n[bounds]\n"feature.request" = "mac.router"\n"memory.query" = "hosted.memory"\n"ticket.submit" = "hosted.factory"`,
            },
          });
          emitMessage(state, {
            correlationId: 'cor_opt_09',
            channel: 'manage',
            opName: 'manage.patch',
            fromId: 'mac.optimizer',
            toId: 'mac.router',
            summary: 'Patch(gen=4, rev="p02c11f4", appliedBy="mac.optimizer")',
            payload: { generation: 4, revision: 'p02c11f4' },
          });
          emitMessage(state, {
            correlationId: 'cor_opt_09',
            channel: 'frontend',
            opName: 'memory.write',
            fromId: 'mac.optimizer',
            toId: 'hosted.memory',
            summary: 'MemoryWrite("speech.partial coalescing cut router p95 by 80%")',
            payload: { tags: ['optimizer', 'latency', 'router'] },
          });
        },
      },
    ],
  },
  {
    id: 'partition-recovery',
    title: 'Network Partition & Autonomous Edge Resilience',
    shortTitle: 'Partition & recovery',
    subtitle:
      'Robot Dog loses Wi-Fi peering. Local coglets keep running deterministically, committing to local unforged refs and holding reports until the link heals.',
    badge: 'RESILIENCE',
    steps: [
      {
        title: '1 · Robot Dog loses iroh peer links (Network Partition)',
        body: 'Wi-Fi drops in the garage. dog.router marks peers unreachable—yet dog.perception and dog.motion continue stepping in-process with zero degradation.',
        apply: (state) => {
          state.runtimes.dog.status = 'partitioned';
          state.telemetry.dogAlert = 'OFFLINE · Running autonomously on local policy';
          state.telemetry.dogPatrolZone = 'Garage · Local loop only';
          stepCoglet(state, 'dog.router', {
            inputSummary: 'peer.disconnect (mac.router, hosted.router)',
            stagedEffects: [],
            logMessage: 'Peer links down · local in-process routing active',
            logLevel: 'warn',
          });
        },
      },
      {
        title: '2 · Autonomous local stepping & hold buffering during outage',
        body: 'dog.perception detects an obstacle and routes nav.waypoint directly to dog.motion through dog.router (2.1ms local hop), while queuing an unsolicited status report in its hold buffer.',
        apply: (state) => {
          state.coglets['dog.perception'].heldMessages.push({
            id: 'held_offline_1',
            opName: 'patrol.obstacle_reroute',
            summary: 'Rerouted around bicycle in garage while partitioned',
            queuedAt: formatSimTime(state.logicalTime),
            correlationId: 'cor_garage_01',
          });
          stepCoglet(state, 'dog.perception', {
            inputSummary: 'lidar.anomaly (bicycle obstacle)',
            stagedEffects: ['nav.waypoint(reroute) -> dog.motion', 'patrol.obstacle_reroute (HELD)'],
            logMessage: 'Rerouted locally · queued report while partitioned',
          });
          stepCoglet(state, 'dog.motion', {
            inputSummary: 'nav.waypoint (reroute)',
            stagedEffects: ['motor.walk_waypoint'],
            logMessage: 'Cleared obstacle smoothly · zero cloud dependency',
          });
          emitMessage(state, {
            correlationId: 'cor_garage_01',
            channel: 'frontend',
            opName: 'nav.waypoint',
            fromId: 'dog.perception',
            toId: 'dog.motion',
            summary: 'Local in-process hop inside dog.runtime (2.1ms)',
            payload: { dx: 0.8, dy: -0.4, local: true },
          });
        },
      },
      {
        title: '3 · Link heals — Unforged refs push & check-in drains cleanly',
        body: 'Wi-Fi returns. dog.router re-peers over iroh/QUIC, pushes its committed git-tree state tips to hosted.router, and delivers its buffered check-in to mac.router.',
        apply: (state) => {
          state.runtimes.dog.status = 'online';
          state.telemetry.dogAlert = null;
          state.telemetry.dogPatrolZone = 'Hallway North · Synced';
          const count = state.coglets['dog.perception'].heldMessages.length;
          state.coglets['dog.perception'].heldMessages = [];
          stepCoglet(state, 'dog.router', {
            inputSummary: 'peer.reconnect + ref push',
            stagedEffects: [
              `presence.check_in(held=${count}) -> mac.router`,
              'unforged.push(refs/coglets/dog.*) -> hosted.router',
            ],
            logMessage: `Re-peered · pushed state refs & flushed ${count} held messages`,
          });
          emitMessage(state, {
            correlationId: 'cor_garage_01',
            channel: 'presence',
            opName: 'presence.check_in',
            fromId: 'dog.router',
            toId: 'mac.router',
            summary: `CheckIn(dog.perception, held=${count}, dropped=0)`,
            payload: { heldCount: count, dropped: 0 },
          });
          emitMessage(state, {
            correlationId: 'cor_garage_01',
            channel: 'manage',
            opName: 'unforged.push',
            fromId: 'dog.router',
            toId: 'hosted.router',
            summary: 'Pushed 2 offline step commits (SHA-256 trees verified)',
            payload: { commits: 2, verified: true },
          });
        },
      },
    ],
  },
];

export function getScenarioById(id: string): ScenarioDefinition {
  return SCENARIOS.find((s) => s.id === id) ?? SCENARIOS[0];
}
