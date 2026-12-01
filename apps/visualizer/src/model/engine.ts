import { createBaseState } from './topology';
import { emitMessage, formatSimTime, getScenarioById, stepCoglet } from './scenarios';
import type { ObservatoryState } from './types';

let toastCounter = 1;

export type CogletPresenceRole = 'attention' | 'present' | 'absent';

export function getCogletPresenceRole(
  state: ObservatoryState,
  cogletId: string,
): CogletPresenceRole {
  if (!state.presence.known) return 'absent';
  if (state.presence.attention === cogletId) return 'attention';
  if (state.presence.present.includes(cogletId)) return 'present';
  return 'absent';
}

export function getRuntimePresenceSummary(
  state: ObservatoryState,
  runtimeId: string,
): {
  hasAttention: boolean;
  presentCount: number;
  heldCount: number;
} {
  const rt = state.runtimes[runtimeId];
  if (!rt) return { hasAttention: false, presentCount: 0, heldCount: 0 };
  let hasAttention = false;
  let presentCount = 0;
  let heldCount = 0;
  for (const cid of rt.cogletIds) {
    const role = getCogletPresenceRole(state, cid);
    if (role === 'attention') hasAttention = true;
    if (role === 'present') presentCount += 1;
    heldCount += state.coglets[cid]?.heldMessages.length ?? 0;
  }
  return { hasAttention, presentCount, heldCount };
}

export function buildStateAtStep(scenarioId: string, targetStep: number): ObservatoryState {
  const scenario = getScenarioById(scenarioId);
  const clamped = Math.max(0, Math.min(scenario.steps.length, targetStep));
  const state = createBaseState(scenario.id);

  for (let i = 1; i <= clamped; i++) {
    state.stepIndex = i;
    state.activeMessageIds = [];
    const def = scenario.steps[i - 1];
    state.narrativeTitle = def.title;
    state.narrativeBody = def.body;
    def.apply(state, i);
  }

  return state;
}

function cloneState(state: ObservatoryState): ObservatoryState {
  return structuredClone(state);
}

function withToast(
  state: ObservatoryState,
  text: string,
  tone: 'info' | 'warn' | 'error' = 'info',
): ObservatoryState {
  state.toast = { id: ++toastCounter, text, tone };
  return state;
}

export function sandboxTogglePresence(
  prev: ObservatoryState,
  cogletId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const coglet = state.coglets[cogletId];
  if (!coglet) return prev;

  if (state.presence.attention === cogletId) {
    return withToast(
      state,
      `${coglet.label} is the attending router — always implicitly present and excluded from limit (ADR-0036).`,
      'warn',
    );
  }

  state.activeMessageIds = [];
  const idx = state.presence.present.indexOf(cogletId);
  if (idx >= 0) {
    state.presence.present.splice(idx, 1);
    state.presence.revision += 1;
    stepCoglet(state, state.presence.attention, {
      inputSummary: `presence.set (-${cogletId})`,
      stagedEffects: [`presence.changed(rev=${state.presence.revision})`],
      logMessage: `Removed ${cogletId} from presence (now ${state.presence.present.length}/${state.presence.limit})`,
    });
    emitMessage(state, {
      correlationId: `cor_pres_${state.presence.revision}`,
      channel: 'presence',
      opName: 'presence.changed',
      fromId: state.presence.attention,
      toId: cogletId,
      summary: `${coglet.label} left presence → autonomous mode (rev ${state.presence.revision})`,
      payload: { removed: [cogletId], revision: state.presence.revision },
    });
    return withToast(
      state,
      `${coglet.label} left presence — still running autonomously; unsolicited reports will hold until check-in.`,
      'info',
    );
  }

  if (state.presence.present.length >= state.presence.limit) {
    return withToast(
      state,
      `Presence limit reached (${state.presence.limit}/${state.presence.limit}). Remove a present coglet first (ADR-0036).`,
      'error',
    );
  }

  state.presence.present.push(cogletId);
  state.presence.revision += 1;
  const flushed = coglet.heldMessages.length;
  coglet.heldMessages = [];

  stepCoglet(state, state.presence.attention, {
    inputSummary: `presence.set (+${cogletId})`,
    stagedEffects: [`presence.changed(rev=${state.presence.revision})`],
    logMessage: `Added ${cogletId} to presence (${state.presence.present.length}/${state.presence.limit})`,
  });
  emitMessage(state, {
    correlationId: `cor_pres_${state.presence.revision}`,
    channel: 'presence',
    opName: 'presence.changed',
    fromId: state.presence.attention,
    toId: cogletId,
    summary: `${coglet.label} entered presence (rev ${state.presence.revision})${flushed ? ` · flushed ${flushed} held` : ''}`,
    payload: { added: [cogletId], revision: state.presence.revision, flushed },
  });
  return withToast(
    state,
    `${coglet.label} is now Present (${state.presence.present.length}/${state.presence.limit})${flushed ? ` · flushed ${flushed} held message${flushed > 1 ? 's' : ''}` : ''}.`,
    'info',
  );
}

export function sandboxSetAttention(
  prev: ObservatoryState,
  routerCogletId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const target = state.coglets[routerCogletId];
  if (!target || target.kind !== 'router') {
    return withToast(state, 'Attention must be assigned to a Router coglet (ADR-0040).', 'error');
  }
  if (state.presence.attention === routerCogletId) return prev;

  const oldAttention = state.presence.attention;
  state.presence.present = state.presence.present.filter((id) => id !== routerCogletId);
  state.presence.attention = routerCogletId;
  state.presence.revision += 1;
  state.activeMessageIds = [];

  stepCoglet(state, routerCogletId, {
    inputSummary: `presence.set (attention -> ${routerCogletId})`,
    stagedEffects: ['presence.changed -> *'],
    logMessage: `Assumed attending router role (rev ${state.presence.revision})`,
  });
  emitMessage(state, {
    correlationId: `cor_attn_${state.presence.revision}`,
    channel: 'presence',
    opName: 'presence.set',
    fromId: oldAttention,
    toId: routerCogletId,
    summary: `Attending router moved ${oldAttention} → ${routerCogletId}`,
    payload: { attention: routerCogletId, revision: state.presence.revision },
  });
  return withToast(
    state,
    `Attention moved to ${target.label} · held queues will deliver to ${target.label} on next check-in.`,
    'info',
  );
}

export function sandboxRequestPresence(
  prev: ObservatoryState,
  cogletId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const coglet = state.coglets[cogletId];
  if (!coglet) return prev;
  state.activeMessageIds = [];

  stepCoglet(state, cogletId, {
    inputSummary: 'local trigger -> presence.request',
    stagedEffects: [`presence.request(high) -> ${state.presence.attention}`],
    logMessage: `Requested immediate attention from ${state.presence.attention}`,
    logLevel: 'warn',
  });
  emitMessage(state, {
    correlationId: `cor_preq_${state.logicalTime}`,
    channel: 'presence',
    opName: 'presence.request',
    fromId: cogletId,
    toId: state.presence.attention,
    summary: `${coglet.label} requests attention (urgency="high", rate-limit 1/min)`,
    payload: { coglet: cogletId, urgency: 'high' },
  });
  return withToast(
    state,
    `${coglet.label} emitted presence.request(urgency="high") → ${state.presence.attention}.`,
    'warn',
  );
}

export function sandboxFlushCheckIn(
  prev: ObservatoryState,
  cogletId?: string,
): ObservatoryState {
  const state = cloneState(prev);
  state.activeMessageIds = [];
  const targets = cogletId
    ? [state.coglets[cogletId]].filter(Boolean)
    : Object.values(state.coglets).filter((c) => c.heldMessages.length > 0);

  if (targets.length === 0) {
    return withToast(state, 'No held messages queued in any router buffer right now.', 'info');
  }

  let totalFlushed = 0;
  for (const cog of targets) {
    const rt = state.runtimes[cog.runtimeId];
    if (rt?.status === 'partitioned') continue;
    const count = cog.heldMessages.length;
    if (count === 0) continue;
    totalFlushed += count;
    cog.heldMessages = [];
    cog.checkInRemainingSec = cog.checkInCadenceSec;
    emitMessage(state, {
      correlationId: `cor_chk_${state.logicalTime}_${cog.id}`,
      channel: 'presence',
      opName: 'presence.check_in',
      fromId: rt.hubRouterId,
      toId: state.presence.attention,
      summary: `CheckIn(${cog.id}: delivered ${count} held msg, dropped=0)`,
      payload: { coglet: cog.id, delivered: count, dropped: 0 },
    });
  }

  if (totalFlushed === 0) {
    return withToast(
      state,
      'Held messages remain buffered on partitioned runtimes until peered links heal.',
      'warn',
    );
  }
  return withToast(
    state,
    `Flushed ${totalFlushed} held message${totalFlushed > 1 ? 's' : ''} via presence.check_in → ${state.presence.attention}.`,
    'info',
  );
}

export function sandboxTogglePartition(
  prev: ObservatoryState,
  runtimeId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const rt = state.runtimes[runtimeId];
  if (!rt) return prev;
  state.activeMessageIds = [];
  const nextStatus = rt.status === 'online' ? 'partitioned' : 'online';
  rt.status = nextStatus;

  stepCoglet(state, rt.hubRouterId, {
    inputSummary: nextStatus === 'partitioned' ? 'peer.disconnect' : 'peer.reconnect',
    logMessage:
      nextStatus === 'partitioned'
        ? 'Runtime partitioned from peer mesh — continuing locally'
        : 'Re-peered over iroh/QUIC — unforged refs syncing',
    logLevel: nextStatus === 'partitioned' ? 'warn' : 'info',
  });

  if (nextStatus === 'online') {
    emitMessage(state, {
      correlationId: `cor_heal_${state.logicalTime}`,
      channel: 'manage',
      opName: 'unforged.sync',
      fromId: rt.hubRouterId,
      toId: state.presence.attention,
      summary: `${rt.label} re-peered & synced unforged state refs`,
      payload: { runtime: runtimeId },
    });
  }

  return withToast(
    state,
    nextStatus === 'partitioned'
      ? `${rt.label} partitioned — its coglets keep stepping autonomously on local policy.`
      : `${rt.label} reconnected to the peered router mesh.`,
    nextStatus === 'partitioned' ? 'warn' : 'info',
  );
}

export function sandboxTriggerVoicePrompt(
  prev: ObservatoryState,
  promptText: string,
): ObservatoryState {
  const state = cloneState(prev);
  state.activeMessageIds = [];
  state.telemetry.macFaceExpression = 'listening';
  state.telemetry.voiceTranscript = `“${promptText}”`;
  state.telemetry.voiceActive = true;
  state.coglets['mac.face'].expression = 'listening';

  const isPresent = getCogletPresenceRole(state, 'mac.face') !== 'absent';
  stepCoglet(state, 'mac.face', {
    inputSummary: `speech.end ("${promptText}")`,
    stagedEffects: isPresent
      ? ['intent.request -> mac.blender', 'speech.backchannel']
      : ['speech.note (held until check-in)'],
    logMessage: `Sandbox utterance: "${promptText}"`,
    inboxLine: { sender: 'mac.adp.audio', event: 'speech.end', text: promptText },
  });
  emitMessage(state, {
    correlationId: `cor_voice_${state.logicalTime}`,
    channel: 'frontend',
    opName: 'intent.request',
    fromId: 'mac.face',
    toId: 'mac.blender',
    summary: `UserIntent("${promptText}")`,
    deliveryState: isPresent ? 'delivered' : 'held',
    payload: { text: promptText },
  });
  if (!isPresent) {
    state.coglets['mac.face'].heldMessages.push({
      id: `held_v_${state.logicalTime}`,
      opName: 'feature.request',
      summary: promptText,
      queuedAt: formatSimTime(state.logicalTime),
      correlationId: `cor_voice_${state.logicalTime}`,
    });
  }
  return withToast(
    state,
    isPresent
      ? `Injected voice utterance into mac.face → dispatched intent.request.`
      : `mac.face is Absent — local step committed, unsolicited hub message held for check-in.`,
    'info',
  );
}

export function sandboxTogglePauseCoglet(
  prev: ObservatoryState,
  cogletId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const cog = state.coglets[cogletId];
  if (!cog) return prev;
  cog.status = cog.status === 'paused' ? 'running' : 'paused';
  cog.logs.unshift({
    time: formatSimTime(state.logicalTime),
    level: 'info',
    message: `Manage port: ${cog.status === 'paused' ? 'paused at clean step boundary' : 'resumed event loop'}`,
    step: cog.step,
  });
  return withToast(
    state,
    `${cog.label} ${cog.status === 'paused' ? 'paused via Manage Port (ready for single-step debugging)' : 'resumed'}.`,
    'info',
  );
}

export function sandboxStepCogletOnce(
  prev: ObservatoryState,
  cogletId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const cog = state.coglets[cogletId];
  if (!cog) return prev;
  state.activeMessageIds = [];
  const role = getCogletPresenceRole(state, cogletId);
  stepCoglet(state, cogletId, {
    inputSummary: 'runtime.step (manage port debug step)',
    stagedEffects: role === 'absent' ? ['status.heartbeat (held)'] : ['status.heartbeat'],
    logMessage: `Committed deterministic step #${cog.step + 1} via manage.step`,
  });
  if (role === 'absent' && cog.kind !== 'router') {
    cog.heldMessages.push({
      id: `held_s_${state.logicalTime}`,
      opName: 'status.heartbeat',
      summary: `Step #${cog.step} committed while absent`,
      queuedAt: formatSimTime(state.logicalTime),
      correlationId: `cor_step_${cog.step}`,
    });
  }
  return withToast(
    state,
    `Stepped ${cog.label} → commit #${cog.step} (tree ${cog.treeHash.slice(0, 8)}).`,
    'info',
  );
}

export function sandboxPushPatch(
  prev: ObservatoryState,
  cogletId: string,
): ObservatoryState {
  const state = cloneState(prev);
  const cog = state.coglets[cogletId];
  if (!cog) return prev;
  state.activeMessageIds = [];
  const nextGen = (cog.patches[0]?.generation ?? 0) + 1;
  const baseRev = cog.policyHash;
  const newRev = `p${(nextGen * 17 + cog.step).toString(16).padStart(2, '0')}e${cog.treeHash.slice(0, 4)}`;
  cog.policyHash = newRev;
  cog.patches.unshift({
    generation: nextGen,
    revision: newRev,
    baseRevision: baseRev,
    ticketId: `tkt_live_${nextGen}`,
    appliedBy: state.presence.attention,
    summary: `Live policy patch gen=${nextGen} merged via manage port`,
    filesChanged: ['code/policy/live_tuning.toml'],
    timestamp: formatSimTime(state.logicalTime),
  });
  stepCoglet(state, cogletId, {
    inputSummary: `manage.patch (gen=${nextGen}, rev=${newRev})`,
    logMessage: `Applied signed Candidate ${newRev} to policy ref`,
    writeFile: {
      path: 'code/policy/live_tuning.toml',
      section: 'code',
      hostOwned: true,
      isNew: true,
      content: `# Live Manage Port Patch gen=${nextGen}\nrevision = "${newRev}"\nbase = "${baseRev}"\nsigned_by = "${state.presence.attention}"`,
    },
  });
  emitMessage(state, {
    correlationId: `cor_patch_${nextGen}`,
    channel: 'manage',
    opName: 'manage.patch',
    fromId: state.presence.attention,
    toId: cogletId,
    summary: `Patch(gen=${nextGen}, rev="${newRev}") -> ${cog.label}`,
    payload: { generation: nextGen, revision: newRev },
  });
  return withToast(
    state,
    `Merged policy patch gen=${nextGen} (${newRev}) into ${cog.label} via Manage Port.`,
    'info',
  );
}
