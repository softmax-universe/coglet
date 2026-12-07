// Trusted fixture factory seam: callers supply offline IO/config, never a
// generator-controlled boolean claiming that the candidate passed.
import { MinecraftRunner } from './runner.mjs';
export async function offlineSimulator() {
  const { SurvivalAide, fullConfig } = await import('./tests/survival-fixture.mjs');
  return { io: new SurvivalAide(), config: structuredClone(fullConfig) };
}
export async function verifyInSimulator({ skill, advertisedOps, simulator = offlineSimulator, maxTicks = 200 }) {
  if (!Number.isInteger(maxTicks) || maxTicks < 1 || maxTicks > 200) throw new Error('maxTicks must be 1..200');
  const { io, config, verify } = await simulator();
  const bounded = { ...structuredClone(config), maxTicks, operations: Object.fromEntries(Object.entries(config.operations).filter(([op]) => advertisedOps.includes(op))) };
  let invalidReceipt = false;
  const guarded = { registry: io.registry.bind(io), pull: io.pull.bind(io) };
  guarded.act = async (...args) => { const receipt = await io.act(...args); if (receipt?.status !== 'done') invalidReceipt = true; return receipt; };
  const runner = new MinecraftRunner({ io: guarded, config: bounded, task: { id: 'synthesis-test', skill: skill.id, params: {} }, skillLibrary: { [skill.id]: skill } });
  for (let ticks = 1; ticks <= maxTicks; ticks++) {
    const result = await runner.tick();
    if (invalidReceipt || result.status !== 'running') {
      if (!result.done || invalidReceipt) throw new Error(`simulation failed: ${result.failed ?? result.error ?? result.status}`);
      if (verify && await verify({ io, runner, result, ticks }) !== true) throw new Error('simulation objective not satisfied');
      return { ticks, status: 'done' };
    }
  }
  throw new Error('simulation tick budget exhausted');
}
