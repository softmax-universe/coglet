import { mkdir, open, link, unlink } from 'node:fs/promises';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { sandboxSkill } from './skill-sandbox.mjs';
import { verifyInSimulator } from './simulation.mjs';
import { skills, reloadSynthesizedSkills, defaultSynthesizedDir } from './library.mjs';
import { ALL_OPERATIONS } from './adapter.mjs';
export { validateSkillSource } from './skill-sandbox.mjs';

export const generationContract = `Return only ESM exporting default { id, description, requiredOps, phrases, step(obs, mem) { ... } }.
id is lowercase slug; requiredOps is a literal array of advertised mc.* names; phrases is a literal lowercase array.
step returns { act: { kind: 'goto', ...arguments, tag: 'unique' } }, {done:true}, {failed:'reason'}, or {}.
Use fresh obs and terminal obs.act receipts to confirm progress; never invent completion.
Supported JS: literal objects/arrays, local const/let, if/return, simple = assignment, arithmetic/comparisons, &&/||/??, optional properties, ternaries.
No imports, globals, calls, functions inside step, loops, dynamic property keys, destructuring, spread, prototypes or host IO.
Only obs and mem are inputs. Mutate mem for state. No task parameters (fixed request-specific skill).
Every action kind must be a literal and its mc.* op declared in requiredOps. Maximum 200 ticks.`;

// An actual production hook: inject the host's authenticated LLM client here.
// Credentials, transport and spend policy never enter generated skill code.
export function createLLMProvider({ generate }) {
  if (typeof generate !== 'function') throw new Error('LLM generate hook required');
  return async ({ request, advertisedOps, attempt, feedback, signal }) => {
    const response = await generate({ signal, messages: [
      { role: 'system', content: generationContract },
      { role: 'user', content: JSON.stringify({ request, advertisedOps, attempt, feedback }) },
    ] });
    return typeof response === 'string' ? response : response?.source;
  };
}
export function fixtureProvider(sources) {
  if (!Array.isArray(sources) || !sources.length) throw new Error('fixture sources required');
  return async ({ attempt }) => sources[Math.min(attempt - 1, sources.length - 1)];
}
async function deadline(fn, ms) {
  const controller = new AbortController();
  let timer;
  try { return await Promise.race([Promise.resolve().then(() => fn(controller.signal)), new Promise((_, reject) => { timer = setTimeout(() => { controller.abort(); reject(new Error('provider deadline exceeded')); }, ms); })]); }
  finally { clearTimeout(timer); }
}
export async function synthesizeSkill({ request, advertisedOps = [], provider, simulator, synthesizedDir = defaultSynthesizedDir, maxAttempts = 2, maxTicks = 200, providerTimeoutMs = 30000 }) {
  const failures = [];
  if (typeof provider !== 'function' || !Number.isInteger(maxAttempts) || maxAttempts < 1 || maxAttempts > 2 || !Number.isInteger(maxTicks) || maxTicks < 1 || maxTicks > 200 || !Number.isInteger(providerTimeoutMs) || providerTimeoutMs < 1 || providerTimeoutMs > 30000) return { kind: 'synthesis_failed', gap_kind: 'synthesis_failed', attempts: 0, failures: [{ stage: 'configuration', reason: 'provider and bounds (attempts 1..2, ticks 1..200, provider timeout 1..30000ms) required' }] };
  // Freeze a copy so a generator cannot expand its own permissions.
  const ops = Object.freeze([...new Set(advertisedOps)]);
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    let stage = 'generation', temp, target, published = false;
    try {
      const source = await deadline(signal => provider({ request: structuredClone(request), advertisedOps: ops, attempt, feedback: structuredClone(failures), signal }), providerTimeoutMs);
      stage = 'static_safety';
      const skill = sandboxSkill(source, ops);
      if (Object.hasOwn(skills, skill.id)) throw new Error('skill ID already loaded');
      stage = 'simulation';
      const proof = await verifyInSimulator({ skill, advertisedOps: ops, simulator, maxTicks });
      stage = 'publication';
      await mkdir(synthesizedDir, { recursive: true, mode: 0o700 });
      target = join(synthesizedDir, `${skill.id}.mjs`);
      temp = join(synthesizedDir, `.${skill.id}.${randomUUID()}.tmp`);
      const handle = await open(temp, 'wx', 0o600);
      try { await handle.writeFile(source); await handle.sync(); } finally { await handle.close(); }
      // Atomic create-only publication: never overwrite an existing skill/rollback.
      await link(temp, target); published = true;
      await unlink(temp); temp = null;
      stage = 'reload';
      // The request's objective qualifies this candidate only. Existing skills
      // must retain their own goals, not pass the newest request's objective.
      // Retain unrelated saved definitions when their body capability is
      // temporarily absent. Only the candidate is granted the live op set;
      // recall/classification and dispatch still gate every loaded definition.
      await reloadSynthesizedSkills({ synthesizedDir, advertisedOps: ALL_OPERATIONS, maxTicks });
      return { kind: 'synthesized', skillId: skill.id, path: target, attempts: attempt, verification: proof };
    } catch (error) {
      failures.push({ attempt, stage, reason: String(error.message).slice(0, 500) });
      if (published) await unlink(target).catch(() => {});
    } finally { if (temp) await unlink(temp).catch(() => {}); }
  }
  // CG-2 owns Factory ticket delivery; this is its typed escalation input.
  return { kind: 'synthesis_failed', gap_kind: 'synthesis_failed', attempts: maxAttempts, failures };
}
