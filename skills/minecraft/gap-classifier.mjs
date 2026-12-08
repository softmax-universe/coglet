import { skillRequirements } from './capabilities.mjs';

// Intent hints, not capability grants. Explicit mc.* names always take priority
// over a rough recall hit. Unknown prose stays a strategy gap, not a fabricated op.
const hints = [
  [/\btrad(?:e|ing)\b|\bbarter\b/i, ['mc.trade']],
  [/\brid(?:e|ing)\b|\bmount\b/i, ['mc.ride']],
  [/\bfish(?:ing)?\b/i, ['mc.fish']],
  [/\b(?:gather|collect|chop)\b/i, ['mc.collect']],
  [/\b(?:go to|walk|navigate)\b/i, ['mc.goto']],
  [/\bfollow\b/i, ['mc.follow']],
  [/\b(?:build|shelter|hut)\b/i, ['mc.blueprint', 'mc.collect']],
  [/\bcraft\b/i, ['mc.craft']],
  [/\bsmelt\b/i, ['mc.smelt']],
  [/\b(?:attack|fight)\b/i, ['mc.attack']],
  [/\b(?:eat|eating)\b/i, ['mc.eat']],
];
export function classifyRequest({ request, recallResult, advertisedOps = [], skills = {} }) {
  const text = typeof request === 'string' ? request : request?.text ?? '';
  const required = new Set(typeof request === 'object' ? request?.requiredOps ?? [] : []);
  for (const op of text.match(/\bmc\.[a-z][a-z0-9_]*/g) ?? []) required.add(op);
  for (const [pattern, ops] of hints) if (pattern.test(text)) for (const op of ops) required.add(op);
  const skillId = recallResult?.skillId ?? recallResult?.skill;
  const definition = Object.hasOwn(skills, skillId ?? '') ? skills[skillId] : null;
  // A rejected rough recall hit is not evidence of the request's body needs.
  const matchedOps = definition && recallResult?.coversIntent !== false ? skillRequirements(skillId, recallResult?.params, skills) : null;
  if (matchedOps) for (const op of matchedOps) required.add(op);
  const available = new Set(advertisedOps);
  const missingOps = [...required].filter(op => !available.has(op)).sort();
  if (missingOps.length) return { kind: 'missing_capability', missingOps, targetRepo: 'softmax-universe/craftmax', rationale: 'Required body operations are not advertised.' };
  if (definition && matchedOps && recallResult?.coversIntent !== false && [...required].every(op => matchedOps.includes(op))) return { kind: 'matched', skillId };
  return { kind: 'missing_skill', requiredOps: [...required].sort(), rationale: required.size ? 'No recalled skill covers this composition of advertised operations.' : 'No exact skill match; intent needs a verified strategy (no unsupported body operation identified).' };
}
