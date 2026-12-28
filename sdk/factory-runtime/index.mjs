export { compileCapsule, replayCapsule, capsuleDigest } from './capsule.mjs';
import { Worker } from 'node:worker_threads';
import { createHash } from 'node:crypto';

export class CancelledError extends Error {
  constructor(cancelledCleanly = false) { super('Skill cancelled'); this.name = 'CancelledError'; this.cancelledCleanly = cancelledCleanly; }
}
const bounded = (n, fallback, min, max) => Number.isFinite(n) ? Math.max(min, Math.min(max, n)) : fallback;
const json = value => JSON.parse(JSON.stringify(value));
const diagnostic = value => {
  let text = String(value || 'Trial rejected');
  while (Buffer.byteLength(JSON.stringify(text)) > 4000) text = text.slice(0, -1);
  return text;
};
const digest = code => `sha256:${createHash('sha256').update(code).digest('hex')}`;
function source(artifact) {
  const code = typeof artifact === 'string' ? artifact : artifact?.code;
  if (typeof code !== 'string' || Buffer.byteLength(code) > 65536) throw new Error('Invalid or oversized skill code');
  if (artifact?.digest && artifact.digest !== digest(code)) throw new Error('Skill digest mismatch');
  if (!/^\s*async\s+function\s+run\s*\(/.test(code)) throw new Error('Expected async function run(ctx, params)');
  return code;
}

/** Execute one invocation. Only JSON data crosses the disposable worker boundary.
 * Adapter cancellation is cooperative: the embedding must honor its signal.
 */
export async function runSkill(artifact, options = {}) {
  const code = source(artifact);
  const profile = options.targetProfile;
  if (profile && profile.runtime_target !== 'js-sandbox-v1') throw new Error('Unsupported runtime target');
  if (artifact?.target && artifact.target !== 'js-sandbox-v1') throw new Error('Unsupported artifact target');
  if (Buffer.byteLength(code) > (profile?.limits?.max_code_bytes ?? 65536) ||
      profile?.limits?.forbidden_tokens?.some(token => code.includes(token)))
    throw new Error('Target code limits exceeded');
  const { targetProfile, primitives = targetProfile?.primitives, act, state = () => ({}),
    params = {}, signal, log = () => {} } = options;
  if (!primitives || typeof primitives !== 'object' || typeof act !== 'function')
    throw new TypeError('primitives and act adapter are required');
  if (signal?.aborted) throw new CancelledError();
  const timeoutMs = bounded(options.timeoutMs, 30000, 1, 3600000);
  const tickMs = bounded(options.tickMs, 100, 1, 100);
  const maxActs = bounded(options.maxActs, 10000, 1, 100000);
  const rate = bounded(options.maxActionsPerSecond, 100, 1, 1000);
  const maxBytes = 65536;
  const snapshot = () => {
    const text = JSON.stringify(state());
    if (typeof text !== 'string' || Buffer.byteLength(text) > maxBytes) throw new Error('State limit exceeded');
    return JSON.parse(text);
  };
  const advertised = new Set(Object.keys(primitives));
  const initialState = snapshot();
  const controller = new AbortController();
  let worker, finished = false, count = 0, windowStart = Date.now(), windowActs = 0, notes = 0;
  const delays = new Set();
  return new Promise((resolve, reject) => {
    let deadline, cancelTimer, pending = 0, guestDone = false, result;
    const complete = () => {
      if (guestDone && pending === 0 && !controller.signal.aborted) finish(null, result);
    };
    const finish = (error, value) => {
      if (finished) return;
      finished = true;
      clearTimeout(deadline); clearTimeout(cancelTimer);
      signal?.removeEventListener('abort', cancel);
      controller.abort();
      for (const timer of delays) clearTimeout(timer);
      Promise.resolve(worker?.terminate()).then(() => {
        if (error) reject(error); else resolve(value);
      }, reject);
    };
    const cancel = () => {
      controller.abort();
      worker?.postMessage({kind:'cancel'});
      // Let cooperative handlers run, then preempt even infinite JS/microtasks.
      cancelTimer ??= setTimeout(() => finish(new CancelledError()), 75);
    };
    worker = new Worker(new URL('./worker.mjs', import.meta.url), {
      workerData: {code, params:json(params), initialState, tickMs, maxBytes},
      resourceLimits: {maxOldGenerationSizeMb:32, maxYoungGenerationSizeMb:8, stackSizeMb:2},
      execArgv: [],
    });
    signal?.addEventListener('abort', cancel, {once:true});
    if (signal?.aborted) cancel();
    deadline = setTimeout(() => finish(new Error('Skill deadline exceeded')), timeoutMs);
    worker.on('error', e => finish(e));
    worker.on('exit', code => {
      // A guest may close its port while the host still owns admitted work.
      if (!finished && (!guestDone || code !== 0)) finish(new Error(`Skill worker exited (${code})`));
    });
    worker.on('message', async message => {
      if (finished) return;
      if (message.kind === 'ready') { options.onReady?.(); return; }
      if (message.kind === 'done' || message.kind === 'error') {
        if (controller.signal.aborted) return finish(new CancelledError(
          message.kind === 'done' && (!message.error || message.error.name === 'CancelledError')));
        const e = message.error;
        if (e) { const error = new Error(e.message); error.name = e.name; finish(error); }
        else {
          // EventEmitter does not await this listener. Retain completion until
          // every earlier capability has settled and its receipt was validated.
          guestDone = true;
          result = message.value;
          complete();
        }
        return;
      }
      if (guestDone || controller.signal.aborted) return;
      pending++;
      try {
        if (typeof message.payload !== 'string' || message.payload.length > maxBytes)
          throw new Error('Capability message limit exceeded');
        const payload = JSON.parse(message.payload);
        let value;
        if (message.kind === 'log') {
          if (++notes > 100) throw new Error('Telemetry limit exceeded');
          log(String(payload).slice(0, 1024)); return;
        } else if (message.kind === 'act') {
          const {op, args} = payload;
          if (op === 'factory.request' || typeof op !== 'string' || !advertised.has(op))
            throw new Error('Unadvertised primitive');
          if (++count > maxActs) throw new Error('Action budget exceeded');
          if (Date.now() - windowStart >= 1000) { windowStart = Date.now(); windowActs = 0; }
          if (++windowActs > rate) throw new Error('Action rate exceeded');
          if (controller.signal.aborted) throw new CancelledError();
          value = await act(op, json(args), {signal:controller.signal});
        } else if (message.kind === 'sleep') {
          const ms = bounded(payload.ms, 0, 0, 10000);
          await new Promise(resolveDelay => {
            const timer = setTimeout(() => { delays.delete(timer); resolveDelay(); }, ms);
            delays.add(timer);
          });
          value = null;
        } else throw new Error('Unknown capability');
        if (finished || controller.signal.aborted) return;
        const reply = JSON.stringify({kind:'reply', id:message.id, value:value ?? null, state:snapshot()});
        if (reply.length > maxBytes) throw new Error('Receipt limit exceeded');
        if (!guestDone) worker.postMessage(JSON.parse(reply));
      } catch (error) {
        // Capability violations are fatal even when the guest catches errors.
        finish(error);
      } finally {
        pending--;
        complete();
      }
    });
  });
}

/** Offline behavioral smoke trial, never installation authority or a safety proof. */
export async function trialSkill(artifact, {primitives, initialState = {}, maxActs = 32,
  timeoutMs = 1000, params = {}} = {}) {
  let actsObserved = 0, cancelledCleanly = false;
  const controller = new AbortController();
  let timeout;
  let abortedAt;
  try {
    await runSkill(artifact, {primitives, params, state:() => initialState,
      signal:controller.signal, timeoutMs:Math.min(timeoutMs + 1000, 11000), maxActs,
      onReady: () => { timeout = setTimeout(() => {
        abortedAt = performance.now(); controller.abort();
      }, bounded(timeoutMs,1000,20,10000)); },
      act: async (op, args) => { actsObserved++; return {ok:true, op, args}; },
    });
    // A finite skill has no residual execution to cancel.
    cancelledCleanly = true;
  } catch (e) {
    if (e.name === 'CancelledError') cancelledCleanly = e.cancelledCleanly && performance.now() - abortedAt < 100;
    else return {ok:false, error:e.message, actsObserved, cancelledCleanly:false};
  } finally { clearTimeout(timeout); }
  return {ok:actsObserved > 0 && cancelledCleanly,
    error:!actsObserved ? 'No advertised primitive observed' : cancelledCleanly ? null : 'Skill did not cancel cooperatively within 100ms', actsObserved, cancelledCleanly};
}

/** The port owns authenticated inbox submission, committed reads and deadlines.
 * submitCapability receives the existing capability-request JSON; its result is
 * {proposal_id, patch}. It must not resolve before that exact request commits.
 */
export async function synthesizeTargetSkill({port, ticket, request, targetProfile, trial}) {
  if (typeof port?.submitCapability !== 'function' || typeof trial !== 'function')
    throw new TypeError('submitCapability port and trial callback required');
  if (!targetProfile || targetProfile.runtime_target !== 'js-sandbox-v1') throw new Error('Executable JS target required');
  if (!/^[a-f0-9]{32}$/.test(ticket)) throw new Error('Invalid ticket identity');
  const repairTicket = createHash('sha256').update(`factory-trial-repair:${ticket}`).digest('hex').slice(0,32);
  let feedback;
  for (let attempt = 0; attempt < 2; attempt++) {
    const result = await port.submitCapability({ticket: attempt ? repairTicket : ticket,
      request:json({...request, ticket:attempt ? repairTicket : ticket, ...(feedback ? {trial_feedback:feedback} : {})}),
      targetProfile:json(targetProfile)});
    const artifact = result?.patch;
    if (artifact?.kind !== 'script' || artifact.target !== targetProfile.runtime_target)
      throw new Error('Factory did not return a matching script');
    if (typeof artifact.code !== 'string' || artifact.digest !== digest(artifact.code) || typeof result.proposal_id !== 'string')
      throw new Error('Invalid retained script identity');
    let report;
    try { source(artifact); report = await trial(artifact); }
    catch (e) { report = {ok:false, error:e.message}; }
    if (report.ok) return {...result, trial:report};
    if (attempt || artifact.repaired_from) throw new Error(`Skill trial failed: ${report.error}`);
    feedback = {proposal_id:result.proposal_id, digest:artifact.digest,
      diagnostics:diagnostic(report.error)};
  }
}
