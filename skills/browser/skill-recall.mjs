import openAndExtract from './skills/open-and-extract.mjs';
import fillFormSafely from './skills/fill-form-safely.mjs';
import triageListAndCommit from './skills/triage-list-and-commit.mjs';
import compareTabsTable from './skills/compare-tabs-table.mjs';
import recoverBarrierOrDialog from './skills/recover-barrier-or-dialog.mjs';
import { runSkill } from './runner.mjs';

// This closed index mirrors each skill's // phrases: declaration. Tests check
// parity. Recall is deterministic and does not load or execute user-supplied code.
export const skills = Object.freeze([
  { name: 'open-and-extract', skill: openAndExtract, phrases: ['open and extract', 'extract text', 'extract tables', 'extract links'] },
  { name: 'fill-form-safely', skill: fillFormSafely, phrases: ['fill form safely', 'fill form'] },
  { name: 'triage-list-and-commit', skill: triageListAndCommit, phrases: ['triage inbox', 'triage list', 'archive matching', 'delete matching', 'approve matching'] },
  { name: 'compare-tabs-table', skill: compareTabsTable, phrases: ['compare tabs', 'compare tables', 'compare pages'] },
  { name: 'recover-barrier-or-dialog', skill: recoverBarrierOrDialog, phrases: ['recover browser barrier', 'recover browser dialog', 'recover navigation'] },
].map(s => Object.freeze({ ...s, phrases: Object.freeze(s.phrases) })));

const quoted = (text, key) => {
  const m = text.match(new RegExp(`\\b${key}\\s+"([^"\\r\\n]+)"`, 'i'));
  return m?.[1];
};
const integer = (text, key) => {
  const m = text.match(new RegExp(`(?:^|\\s)${key}(?:\\s+(\\S+)|$)`, 'i'));
  if (!m) return undefined;
  if (!m[1] || !/^\d+$/.test(m[1])) throw new Error('invalid_integer_token');
  const n = Number(m[1]);
  if (!Number.isSafeInteger(n)) throw new Error('unsafe_integer');
  return n;
};

/** Supported controlled-natural-language grammar is documented in README.md. */
export function recall(request) {
  if (typeof request !== 'string' || request.length > 16384) return null;
  const text = request.trim();
  const candidates = skills.flatMap(s => s.phrases.map(phrase => ({ ...s, phrase })))
    .filter(s => text.toLowerCase() === s.phrase || text.toLowerCase().startsWith(`${s.phrase} `))
    .sort((a, b) => b.phrase.length - a.phrase.length || a.name.localeCompare(b.name));
  if (!candidates.length) return null;
  const chosen = candidates[0];
  try {
    // Do not change URL bytes (including identifiers in queries). The caller's
    // host remains responsible for allowlists and secret-query scrubbing.
    const command = text.replace(/"(?:[^"\\]|\\.)*"/g, '');
    const urls = command.match(/https?:\/\/[^\s"<>]+/g) || [];
    const tab_id = integer(command, 'tab');
    const base = urls.length ? { url: urls[0] } : { tab_id };
    let params;
    if (chosen.name === 'open-and-extract') params = { ...base,
      mode: /\btables\b/i.test(chosen.phrase) || /\bmode tables\b/i.test(text) ? 'tables'
        : /\blinks\b/i.test(chosen.phrase) || /\bmode links\b/i.test(text) ? 'links' : 'article',
      nextLabel: quoted(text, 'next'), maxPages: integer(command, 'pages') ?? 1,
      keep: !/\bwithout keep\b/i.test(command) };
    else if (chosen.name === 'fill-form-safely') {
      const assignment = /("(?:[^"\\]|\\.)*")\s*=\s*("(?:[^"\\]|\\.)*"|true|false)(?=\s|$)/g;
      const fields = [...text.matchAll(assignment)]
        .map(m => ({ name: JSON.parse(m[1]), value: JSON.parse(m[2]) }));
      const remainder = text.replace(assignment, '').replace(/"(?:[^"\\]|\\.)*"/g, '')
        .replace(/https?:\/\/[^\s"<>]+/g, '');
      if (remainder.includes('=') || fields.some(f => !f.name)) return null;
      if (!fields.length) return null;
      params = { ...base, fields, submit: quoted(text, 'submit'), summary: quoted(text, 'summary') };
    } else if (chosen.name === 'triage-list-and-commit') {
      const verb = chosen.phrase.split(' ')[0];
      params = { ...base, match: quoted(text, 'matching') || quoted(text, 'match'),
        action: quoted(text, 'action') || ({ archive: 'Archive', delete: 'Delete', approve: 'Approve' })[verb],
        summary: quoted(text, 'summary') };
      if (quoted(text, 'rows')) params.selection = { rowPrefix: quoted(text, 'rows'),
        selected: quoted(text, 'selected'), unselected: quoted(text, 'unselected'), countTemplate: quoted(text, 'count') };
      if (!params.match || !params.action) return null;
    } else if (chosen.name === 'compare-tabs-table') params = { urls };
    else params = { tab_id, stop: chosen.phrase.endsWith('dialog') ? 'dialog'
      : chosen.phrase.endsWith('navigation') ? 'navigated' : 'permission_denied',
      resumeTarget: quoted(text, 'resume'), commitTarget: quoted(text, 'commit'), summary: quoted(text, 'summary') };
    if (chosen.name === 'compare-tabs-table' ? urls.length < 2
      : (!urls.length && tab_id === undefined)) return null;
    return { name: chosen.name, skill: chosen.skill, params };
  } catch { return null; }
}
export async function runRequest(request, options = {}) {
  const recalled = recall(request);
  if (!recalled) return { outcome: 'refused', detail: 'no_deterministic_skill_match', operations: [], results: [] };
  return runSkill({ ...options, skill: recalled.skill, params: recalled.params });
}
