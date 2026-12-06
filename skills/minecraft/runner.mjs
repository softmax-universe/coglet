import { checkConfig, registration, capability, translate, normalize } from './adapter.mjs';
import { validateContract, validateReceipt } from './schema.mjs';
import { checkTask, skills } from './library.mjs';

// IO is the AIDE CLI boundary; fixtures use this same interface, not a different runner.
export class MinecraftRunner {
  constructor({ io, config, task, snapshot, save = async () => {} }) {
    this.io = io;
    this.config = checkConfig(config);
    this.task = checkTask(task);
    this.save = save;
    const binding = { app: config.app, body: config.body, owner: config.owner, state: config.state, query: config.query ?? null, operations: config.operations };
    this.state = snapshot ? structuredClone(snapshot) : { task: this.task, binding, mem: {}, sequence: 0, last: null, status: 'running' };
    if (JSON.stringify(this.state.task) !== JSON.stringify(this.task)) throw new Error('checkpoint task does not match command');
    if (JSON.stringify(this.state.binding) !== JSON.stringify(binding)) throw new Error('checkpoint app/body/owner/capability binding changed; reconcile instead of resuming');
    if (this.state.status === 'in_flight') this.state.status = 'outcome_unknown';
  }
  async checkpoint() { await this.save(structuredClone(this.state)); }
  async app() { return registration(await this.io.registry(this.config.app), this.config); }
  async observe() {
    const app = await this.app();
    const stateArgs = { body: this.config.body };
    capability(app, 'pull', this.config.state, stateArgs);
    const state = await this.io.pull(this.config.state, stateArgs, this.config.app);
    validateContract(state, 'events/mc.state.json');
    if (state.body !== this.config.body) throw new Error('state belongs to another body');
    const queries = {};
    if (this.config.query) {
      for (const what of ['inventory', 'nearest_blocks', 'entities']) {
        const payload = { body: this.config.body, deadline_s: 10, args: { what } };
        validateContract(payload, 'ops/mc.query.json');
        capability(app, 'pull', this.config.query, payload);
        const result = validateReceipt(await this.io.pull(this.config.query, payload, this.config.app), 'mc.query');
        if (result.status !== 'done' || result.evidence.what !== what) throw new Error('query failed or answered a different question');
        queries[what] = result.evidence;
      }
    }
    return normalize(state, queries, { ...this.config, task: this.task, last: this.state.last, sequence: ++this.state.sequence });
  }
  async tick() {
    if (this.state.status !== 'running') return this.result();
    try {
      const obs = await this.observe(); // Always a fresh pull after an act; no buffered pre-act state.
      if (obs.bodyTask !== null) throw new Error('body busy: do not adopt another running action');
      const output = skills[this.task.skill].policy(obs, this.state.mem) || {};
      if (output.failed) { this.state.status = 'failed'; this.state.error = output.failed; }
      else if (output.act) {
        const { op, name, payload } = translate(output.act, this.config);
        const app = await this.app(); // Refresh registration immediately before every mutation.
        capability(app, 'act', name, payload);
        // Persist intent BEFORE invoking the side effect. A crash or lost receipt never replays it.
        this.state.status = 'in_flight';
        this.state.intent = { op, name, payload, tag: output.act.tag };
        await this.checkpoint();
        let receipt;
        try {
          receipt = validateReceipt(await this.io.act(name, payload, this.config.app), op, payload);
        } catch (error) {
          this.state.status = 'outcome_unknown';
          this.state.error = `outcome unknown: ${error.message}; inspect body state before any new task`;
          await this.checkpoint();
          return this.result();
        }
        this.state.last = { ...receipt, tag: output.act.tag };
        this.state.status = 'running';
        delete this.state.intent;
      } else if (output.done === true) this.state.status = 'done';
      if (this.state.sequence >= (this.config.maxTicks ?? 6000) && this.state.status === 'running') {
        this.state.status = 'failed'; this.state.error = 'skill exhausted its tick budget';
      }
      await this.checkpoint();
    } catch (error) {
      // A failed checkpoint after dispatch is also uncertain, not permission to retry.
      if (this.state.status === 'in_flight') this.state.status = 'outcome_unknown';
      else if (this.state.status !== 'outcome_unknown') this.state.status = 'failed';
      this.state.error = error.message;
      await this.checkpoint();
    }
    return this.result();
  }
  result() {
    return { done: this.state.status === 'done', ...(this.state.status === 'failed' ? { failed: this.state.error } : {}), status: this.state.status, ...(this.state.status === 'outcome_unknown' ? { unknown: true, error: this.state.error || 'interrupted act: reconcile body before proceeding' } : {}) };
  }
}
