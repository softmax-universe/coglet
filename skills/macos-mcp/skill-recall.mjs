import query from './skills/query-mcp-tool.mjs';
import write from './skills/stage-mcp-write.mjs';
import script from './skills/run-pinned-shortcut.mjs';
import step from './skills/supervised-ui-step.mjs';
import { runSkill } from './runner.mjs';

export const skills = Object.freeze([
  { name: 'query-mcp-tool', skill: query, phrases: ['query mcp tool', 'read connected app'] },
  { name: 'stage-mcp-write', skill: write, phrases: ['stage mcp write', 'change connected app'] },
  { name: 'run-pinned-shortcut', skill: script, phrases: ['run pinned shortcut', 'run pinned template'] },
  { name: 'supervised-ui-step', skill: step, phrases: ['supervised ui step', 'supervised macos step'] },
].map(s => Object.freeze({ ...s, phrases: Object.freeze(s.phrases) })));

// Exact controlled phrase, with structured params supplied separately. No
// substring matching, inferred mutations, dynamic imports or inference fallback.
export function recall(request) {
  if (typeof request !== 'string' || request.length > 256) return null;
  const text = request.trim().toLowerCase();
  return skills.find(s => s.phrases.includes(text)) || null;
}
export async function runRequest(request, options = {}) {
  const found = recall(request);
  if (!found) return { outcome: 'refused', detail: 'no_deterministic_skill_match', operations: [] };
  return runSkill({ ...options, skill: found.skill });
}
