import {observe, lower, key, footprint, sizeOf} from './_toolbox.mjs';

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
function observed(act, obs, before) {
  const b = act.target && obs.occupancy.get(key(act.target));
  const complete = b && b.progress >= 1 && b.team === obs.team;
  switch (act.type) {
    case 'place': return complete && b.name === act.block && b.rotation === act.rotation;
    case 'deconstruct': return before && !b && obs.ground.has(key(act.target));
    case 'rotate': return complete && before && b.id === before.id && b.name === before.name &&
      b.rotation === (before.rotation + act.rotation + 4) % 4;
    case 'configure': {
      const c = act.config;
      if (!complete) return false;
      if (c.kind === 'scalar') return same(b.config, [c.type, c.value]);
      if (c.kind === 'point') return same(b.config, [6, c.dx, c.dy]);
      if (c.kind === 'text') return same(b.config, [7, c.value]);
      if (c.kind === 'reset') return same(b.config, [-1]);
      if (c.kind === 'points') return same(b.config, [9, ...c.value]);
      if (c.kind === 'bytes') return same(b.config, [8, ...c.value]);
      return false;
    }
    case 'mine': return obs.builder?.mineX === act.target.x && obs.builder?.mineY === act.target.y;
    // A move is a directional input, not a destination or guaranteed displacement.
    // Processor code is compressed, so configuration bytes do not prove code equality.
    // These require a correlated, later authoritative succeeded/OK receipt.
    default: return false;
  }
}

/** In-memory, single-stream deterministic executor; no transport, grants or native engine.
 * The caller dispatches each returned command ONCE and returns native feedback with
 * the exact dispatch identity. A missing receipt is uncertain, NEVER safe to resend.
 */
export class Runner {
  constructor(skill, {planId, streamId, mem = {}}) {
    if (typeof skill !== 'function' || !planId || !streamId) throw new Error('RUNNER_IDENTITY');
    this.skill = skill;
    this.planId = planId;
    this.streamId = streamId;
    this.mem = structuredClone(mem);
    this.entries = null;
    this.epoch = 0;
    this.lastTick = -1;
    this.lastDispatch = -1;
    this.paused = false;
    this.failed = null;
    this.blocked = new Set();
  }
  plan(obs) {
    const result = this.skill({...obs, blocked: new Set([...obs.blocked, ...this.blocked])}, structuredClone(this.mem));
    if (!Array.isArray(result?.act) || result.act.length > 4096) throw new Error('SKILL_OUTPUT');
    this.mem = structuredClone(result.mem ?? this.mem);
    const future = new Map(obs.occupancy);
    this.entries = result.act.map((act, index) => {
      const b = act.type === 'deconstruct' && future.get(key(act.target));
      const expected = b ? {name: b.name, team: b.team, x: b.x, y: b.y, size: b.size} : null;
      if (act.type === 'place' && sizeOf(obs, act.block)) {
        const planned = {...act.target, name: act.block, team: obs.team, size: sizeOf(obs, act.block)};
        for (const p of footprint(planned, planned.size)) future.set(key(p), planned);
      } else if (act.type === 'deconstruct' && b) {
        for (const p of footprint(b, b.size)) future.delete(key(p));
      }
      return {act: structuredClone(act), index, expected,
        ruinApproval: !!b && obs.context.recoverableRuins?.includes(key(act.target)),
        jamApproval: !!b && obs.context.jammedBelts?.includes(key(act.target)),
        intentId: `${this.planId}:${this.epoch}:${index}`, state: 'ready', attempt: 0, retries: 0, retryAt: 0};
    });
  }
  step(input, feedback = [], streamId = this.streamId) {
    if (streamId !== this.streamId) throw new Error('STREAM_CHANGED_NEW_RUNNER_REQUIRED');
    const obs = observe(input), tick = obs.stateVersion;
    if (tick < this.lastTick) throw new Error('STATE_VERSION_REGRESSION');
    if (this.scope !== undefined && this.scope !== obs.scope) throw new Error('OBSERVATION_SCOPE_CHANGED');
    this.scope = obs.scope;
    this.lastTick = tick;
    if (!this.entries) this.plan(obs);
    const results = [], commands = [];
    const report = (e, status, reasonCode, nativeStatus) => {
      const r = {version: 'v0', planId: this.planId, intentId: e.intentId, index: e.index,
        stateVersion: tick, status, reasonCode};
      if (nativeStatus !== undefined) r.nativeStatus = nativeStatus;
      results.push(r);
    };
    let reroute = false;
    for (const f of feedback) {
      const e = this.entries[f.index];
      if (!e || f.streamId !== this.streamId || f.planId !== this.planId || f.intentId !== e.intentId || f.attempt !== e.attempt ||
          !Number.isSafeInteger(f.stateVersion) || f.stateVersion < e.sentAt || f.stateVersion > tick ||
          !['sent', 'accepted'].includes(e.state)) continue;
      if (f.status === 'succeeded' && f.reasonCode === 'OK') {
        // Completion cannot precede native admission, nor share its tick.
        if (e.state === 'accepted' && f.stateVersion > e.acceptedAt && tick > e.acceptedAt &&
            (observed(e.act, obs, e.before) || ['move', 'set_processor_code'].includes(e.act.type) ||
              e.act.type === 'deconstruct' && !e.before)) {
          e.state = 'done'; report(e, 'succeeded', 'OK');
        }
        continue;
      }
      const native = f.nativeStatus;
      if (f.status === 'accepted' && f.reasonCode === 'ACCEPTED' && native === 'accepted') {
        if (e.state === 'sent') {
          e.state = 'accepted'; e.acceptedAt = f.stateVersion;
          report(e, 'accepted', 'ACCEPTED', native);
        }
      } else if (f.status === 'failed' && native && native !== 'accepted' && e.state === 'sent') {
        report(e, 'failed', 'EXECUTION_ERROR', native);
        if (native === 'queue-full' || ['invalid-place', 'invalid-break'].includes(native) && obs.plans.length >= 64) {
          e.state = 'ready'; e.retryAt = tick + Math.min(240, 6 * 2 ** Math.min(e.retries++, 6));
        } else if (native === 'builder-dead' || native === 'unit-dead') {
          e.state = 'ready'; this.paused = true;
          this.deadBuilder = e.builderId ?? null;
          this.deadAt = f.stateVersion;
        } else if (native === 'invalid-place') {
          this.blocked.add(key(e.act.target)); reroute = true;
        } else {
          e.state = 'failed'; this.failed = native;
        }
      }
    }
    if (reroute) {
      // At most one submitted action exists. Never discard an admitted prefix.
      this.epoch++; this.plan(obs);
    }
    for (const e of this.entries) if (e.state === 'accepted' && tick > e.acceptedAt && observed(e.act, obs, e.before)) {
      e.state = 'done'; report(e, 'succeeded', 'OK');
    }
    if (obs.builderKnown && (!obs.builder || obs.builder.health <= 0)) this.paused = true;
    if (this.paused && tick > (this.deadAt ?? -1) && obs.builder?.health > 0 &&
        (this.deadBuilder == null || obs.builder.id !== this.deadBuilder)) {
      this.paused = false;
      this.mem.anchor = {x: obs.builder.x, y: obs.builder.y, core: obs.core && key(obs.core)};
    }
    const pending = this.entries.find(e => e.state !== 'done');
    if (!this.paused && pending?.state === 'accepted' && tick > pending.acceptedAt && obs.unitsComplete &&
        ['place', 'deconstruct'].includes(pending.act.type) &&
        pending.builderId !== undefined && obs.builder && pending.builderId !== obs.builder.id &&
        !obs.units.some(u => u.id === pending.builderId && u.health > 0) &&
        !obs.plans.some(p => p[0] === pending.act.target.x && p[1] === pending.act.target.y)) {
      // Only a full fresh unit layer proving loss of the old executing builder
      // permits resubmission of its now-lost native queue. Mere silence does not.
      pending.state = 'ready'; pending.retryAt = tick;
    }
    const currentTarget = pending?.act.target && obs.occupancy.get(key(pending.act.target));
    const targetTiles = pending?.act.target ? footprint(
      pending.act.type === 'deconstruct' && currentTarget ? currentTarget : pending.act.target,
      pending.act.type === 'place' ? sizeOf(obs, pending.act.block) ?? 1 :
        pending.act.type === 'deconstruct' ? currentTarget?.size ?? 1 : 1) : [];
    const queueConflict = targetTiles.some(p => obs.planTiles.has(key(p)));
    if (!this.paused && !this.failed && pending?.state === 'ready' && !queueConflict && obs.plans.length < 64 &&
        tick >= pending.retryAt && tick > this.lastDispatch) {
      try {
        if (pending.act.type === 'deconstruct') {
          const shape = currentTarget ? {name: currentTarget.name, team: currentTarget.team,
            x: currentTarget.x, y: currentTarget.y, size: currentTarget.size} : null;
          if (!same(shape, pending.expected) || pending.ruinApproval &&
              !obs.context.recoverableRuins?.includes(key(pending.act.target)) || pending.jamApproval &&
              !obs.context.jammedBelts?.includes(key(pending.act.target))) throw new Error('TARGET_CHANGED');
        }
        const command = lower(pending.act, obs.catalog);
        if (Buffer.byteLength(JSON.stringify([command])) > 49152) throw new Error('COMMAND_BYTES');
        pending.state = 'sent'; pending.sentAt = tick; pending.attempt++;
        pending.builderId = obs.builder?.id;
        pending.before = pending.act.target && structuredClone(obs.occupancy.get(key(pending.act.target)));
        this.lastDispatch = tick;
        const {index, intentId, attempt} = pending;
        // mine/move are native-only extensions, not added to mindister's six-intent enum.
        const intent = ['mine', 'move'].includes(pending.act.type) ? null :
          {version: 'v0', intentId, ...structuredClone(pending.act)};
        commands.push({streamId: this.streamId, planId: this.planId, intentId, index, attempt, stateVersion: tick, intent, command});
      } catch (error) {
        pending.state = 'failed'; this.failed = error.message;
        report(pending, 'failed', 'EXECUTION_ERROR');
      }
    }
    if (!this.paused && !this.failed && pending?.state === 'accepted' &&
        ['place', 'deconstruct'].includes(pending.act.type) && obs.builder && tick > (this.lastApproach ?? -1)) {
      const range = obs.catalog.unitTypes?.find(u => u.name === obs.builder.name)?.buildRange;
      const dx = pending.act.target.x - obs.builder.x, dy = pending.act.target.y - obs.builder.y;
      const length = Math.hypot(dx, dy);
      if (Number.isFinite(range) && range > 0 && length > range * 0.8) {
        commands.push({streamId: this.streamId, planId: this.planId, index: -1,
          intentId: `${pending.intentId}:approach:${tick}`, attempt: 1, stateVersion: tick,
          intent: null, auxiliary: true, command: ['move', dx / length, dy / length]});
        this.lastApproach = tick;
      }
    }
    return {planId: this.planId, stateVersion: tick, commands, results,
      remainingIndices: this.entries.filter(e => e.state !== 'done').map(e => e.index),
      status: this.failed ? 'failed' : this.paused ? 'paused' : this.entries.every(e => e.state === 'done') ? 'succeeded' : 'running',
      error: this.failed, mem: structuredClone(this.mem)};
  }
}
