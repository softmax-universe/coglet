import { runSkill, CancelledError } from './index.mjs';

const copy = value => {
  const text = JSON.stringify(value);
  if (typeof text !== 'string' || Buffer.byteLength(text) > 65536) throw new Error('Actor JSON limit exceeded');
  return JSON.parse(text);
};

/** One runner per body. No planner/provider is available to the inner loop.
 * act must settle after abort only when the physical operation is drained.
 * A non-cooperating adapter blocks replacement, never permits overlapping work.
 * Callbacks are telemetry sinks, not planner calls; they must not throw.
 */
export class ActorRunner {
  constructor({ bodyId, programs = {}, act, state = () => ({}), primitives,
    onProgress = () => {}, onEscalate = () => {}, progressEvery = 5, ...limits }) {
    if (typeof bodyId !== 'string' || !bodyId || typeof act !== 'function') throw new TypeError('bodyId and act required');
    this.bodyId = bodyId;
    this.programs = programs;
    this.options = { act, state, primitives, ...limits };
    this.onProgress = onProgress;
    this.onEscalate = onEscalate;
    this.progressEvery = Math.max(1, Math.floor(progressEvery) || 5);
    this.current = null;
    this.tail = Promise.resolve();
    this.generation = 0;
  }

  /** Returns immediately: {body_id, generation, done: Promise<terminal>}.
   * done never rejects; status is completed/cancelled/surprise/needs_help.
   * The new script starts only after prior script AND adapter drain settle.
   */
  assignProgram({ program, params = {} }) {
    const artifact = typeof program === 'string' ? this.programs[program] : program;
    if (!artifact) throw new Error('Unknown actor program');
    const executable = typeof artifact === 'string' ? artifact : copy(artifact);
    const input = copy(params);
    this.interrupt();
    const controller = new AbortController();
    const generation = ++this.generation;
    const flight = { generation, controller, params: input, steps: 0 };
    this.current = flight;
    const previous = this.tail;
    const done = previous.then(async () => {
      if (controller.signal.aborted) return this.terminal(flight, 'cancelled');
      const pending = new Set();
      const act = async (op, args, options) => {
        if (controller.signal.aborted) throw new CancelledError();
        if (op.startsWith('llm.') || op === 'factory.request') throw new Error('Actor cannot invoke LLM or Factory');
        const operation = Promise.resolve().then(() => {
          if (controller.signal.aborted) throw new CancelledError();
          return this.options.act(op, args, { ...options, body_id: this.bodyId, generation });
        });
        pending.add(operation);
        try {
          const receipt = await operation;
          if (controller.signal.aborted) throw new CancelledError();
          if (receipt?.needs_help) { const e = new Error('Program needs help'); e.name = 'NeedsHelp'; throw e; }
          if (receipt?.ok === false || receipt?.surprise) throw new Error('Adapter refused program step');
          flight.steps++;
          if (flight.steps % this.progressEvery === 0 && flight.steps / this.progressEvery <= 100) this.notify(this.onProgress, {
            kind: 'actor.progress', body_id: this.bodyId, generation, steps: flight.steps,
          });
          return receipt;
        } finally { pending.delete(operation); }
      };
      let status = 'completed', value;
      try {
        value = await runSkill(executable, { ...this.options, act, params: input, signal: controller.signal,
          state: () => ({ ...copy(this.options.state()), actor_steer: copy(flight.params) }) });
        if (value?.needs_help) status = 'needs_help';
      } catch (error) {
        status = controller.signal.aborted ? 'cancelled' : error.name === 'NeedsHelp' ? 'needs_help' : 'surprise';
      } finally {
        // runSkill terminates the script, but adapter futures may outlive it.
        // Wait for their real settlement before releasing this body's tail.
        await Promise.allSettled([...pending]);
      }
      if (controller.signal.aborted) status = 'cancelled';
      return this.terminal(flight, status, value);
    });
    this.tail = done.then(() => {});
    return { body_id: this.bodyId, generation, done };
  }

  replaceProgram(assignment) { return this.assignProgram(assignment); }
  interrupt() {
    this.current?.controller.abort();
    return this.tail;
  }
  stop() { return this.interrupt(); }
  steer(params) {
    if (!this.current || this.current.controller.signal.aborted) return false;
    this.current.params = copy(params);
    return true;
  }
  notify(callback, event) { try { callback(event); } catch { /* telemetry cannot own execution */ } }
  terminal(flight, status, value) {
    const event = { kind: 'actor.escalate', body_id: this.bodyId, generation: flight.generation,
      reason: status, steps: flight.steps, ...(value === undefined ? {} : { value }) };
    if (this.current === flight) this.current = null;
    if (status !== 'cancelled') this.notify(this.onEscalate, event);
    return { ...event, status };
  }
  /** Private host protocol entry; caller authenticates Brain and body ownership. */
  handle({ kind, body_id, ...payload }) {
    if (body_id !== this.bodyId) throw new Error('Actor body mismatch');
    switch (kind) {
      case 'actor.assign_program': return this.assignProgram(payload);
      case 'actor.replace_program': return this.replaceProgram(payload);
      case 'actor.interrupt': return this.interrupt();
      case 'actor.stop': return this.stop();
      case 'actor.steer': return this.steer(payload.params);
      default: throw new Error('Unknown actor command');
    }
  }
}
