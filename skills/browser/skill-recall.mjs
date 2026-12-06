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

// Consume the WHOLE controlled-language request. Searching for a submit/action
// substring would turn "without submit" or a malformed field into final intent.
class Reader {
  constructor(text) { this.rest = text.trim(); }
  take(pattern) {
    const m = this.rest.match(pattern);
    if (!m) throw new Error('unsupported_grammar');
    this.rest = this.rest.slice(m[0].length).trimStart();
    return m[0];
  }
  word() { return this.take(/^[^\s"=]+(?=\s|$)/); }
  string() { return JSON.parse(this.take(/^"(?:[^"\\]|\\.)*"/)); }
  integer() {
    const token = this.word();
    if (!/^\d+$/.test(token) || !Number.isSafeInteger(Number(token))) throw new Error('invalid_integer');
    return Number(token);
  }
  target() {
    if (/^https?:\/\//.test(this.rest)) return { url: this.take(/^https?:\/\/[^\s"<>]+(?=\s|$)/) };
    const token = this.word();
    if (token.toLowerCase() === 'tab') return { tab_id: this.integer() };
    throw new Error('invalid_target');
  }
}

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
    const reader = new Reader(text.slice(chosen.phrase.length));
    const seen = new Set();
    function clause() {
      const key = reader.word().toLowerCase();
      if (seen.has(key)) throw new Error('duplicate_clause');
      seen.add(key);
      return key;
    }
    let params;
    if (chosen.name === 'open-and-extract') {
      params = { ...reader.target(), mode: chosen.phrase.includes('tables') ? 'tables'
        : chosen.phrase.includes('links') ? 'links' : 'article', maxPages: 1, keep: true };
      while (reader.rest) {
        const key = clause();
        if (key === 'mode') {
          params.mode = reader.word().toLowerCase();
          if (!['article', 'text', 'tables', 'links'].includes(params.mode)) return null;
        } else if (key === 'next') params.nextLabel = reader.string();
        else if (key === 'pages') params.maxPages = reader.integer();
        else if (key === 'without' && reader.word().toLowerCase() === 'keep') params.keep = false;
        else return null;
      }
    } else if (chosen.name === 'fill-form-safely') {
      params = { ...reader.target(), fields: [] };
      while (reader.rest.startsWith('"')) {
        const name = reader.string();
        reader.take(/^=/);
        const value = reader.rest.startsWith('"') ? reader.string() : JSON.parse(reader.word());
        if (!name || !['string', 'boolean'].includes(typeof value)
            || params.fields.some(f => f.name === name)) return null;
        params.fields.push({ name, value });
      }
      if (!params.fields.length || params.fields.length > 100) return null;
      while (reader.rest) {
        const key = clause();
        if (key === 'submit') params.submit = reader.string();
        else if (key === 'summary') params.summary = reader.string();
        else return null;
      }
    } else if (chosen.name === 'triage-list-and-commit') {
      const verb = chosen.phrase.split(' ')[0];
      const match = chosen.phrase.endsWith('matching') && reader.rest.startsWith('"') ? reader.string() : undefined;
      params = { ...reader.target(), match,
        action: ({ archive: 'Archive', delete: 'Delete', approve: 'Approve' })[verb] };
      while (reader.rest) {
        const key = clause();
        if (['match', 'matching'].includes(key)) {
          if (params.match !== undefined) return null;
          params.match = reader.string();
        } else if (key === 'action') {
          const action = reader.string();
          if (params.action && params.action.toLowerCase() !== action.toLowerCase()) return null;
          params.action = action;
        } else if (key === 'summary') params.summary = reader.string();
        else if (['rows', 'selected', 'unselected', 'count'].includes(key)) {
          params.selection ||= {};
          params.selection[({ rows: 'rowPrefix', count: 'countTemplate' })[key] || key] = reader.string();
        } else return null;
      }
      if (!params.match || !params.action) return null;
    } else if (chosen.name === 'compare-tabs-table') {
      params = { urls: [] };
      while (reader.rest) {
        const target = reader.target();
        if (!target.url) return null;
        params.urls.push(target.url);
      }
      if (params.urls.length < 2 || params.urls.length > 20) return null;
    } else {
      params = { ...reader.target(), stop: chosen.phrase.endsWith('dialog') ? 'dialog'
        : chosen.phrase.endsWith('navigation') ? 'navigated' : 'permission_denied' };
      if (params.tab_id === undefined) return null;
      while (reader.rest) {
        const key = clause();
        if (!['resume', 'commit', 'summary'].includes(key)) return null;
        params[({ resume: 'resumeTarget', commit: 'commitTarget', summary: 'summary' })[key]] = reader.string();
      }
      if (params.resumeTarget && params.commitTarget) return null;
      if (params.commitTarget && !params.summary) return null;
    }
    return { name: chosen.name, skill: chosen.skill, params };
  } catch { return null; }
}
export async function runRequest(request, options = {}) {
  const recalled = recall(request);
  if (!recalled) return { outcome: 'refused', detail: 'no_deterministic_skill_match', operations: [], results: [] };
  return runSkill({ ...options, skill: recalled.skill, params: recalled.params });
}
