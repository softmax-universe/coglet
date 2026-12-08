// Adapted from coworld-minecraft/bot/skills/skill-recall.js; see THIRD_PARTY_NOTICES.md.
// Keep owner-only, unambiguous whole-command dispatch; no overlap guesses, models or bot APIs.
import { loadPhraseIndex, checkTask } from './library.mjs';
import { skillAvailability } from './capabilities.mjs';
// The library snapshot changes atomically; never cache the phrase index.
const coord = '(-?\\d+)';
const XYZ = `${coord}[, ]+${coord}[, ]+${coord}`;
const point = m => ({ x: Number(m[1]), y: Number(m[2]), z: Number(m[3]) });
export function skillRequest(line, { requester, owner, registry, config } = {}) {
  if (!owner || requester !== owner || typeof line !== 'string' || line.length > 240) return null;
  // Normalize spacing/case for matching phrases, but preserve case-sensitive resource/player IDs.
  const text = line.trim().replace(/^please\s+/i, '').replace(/[.!]+$/, '').replace(/\s+/g, ' ');
  if (/[?"'“”`]/.test(text) || /\b(?:not|never|don't|stop|cancel|and|then|or|after|before|unless|if|without)\b/i.test(text)) return null;
  const hits = [];
  for (const { skill, phrase } of loadPhraseIndex()) {
    if (text.slice(0, phrase.length).toLowerCase() !== phrase || (text.length > phrase.length && text[phrase.length] !== ' ')) continue;
    const tail = text.slice(phrase.length).trim();
    let params = {}, m;
    if (['gather-wood', 'mine-stone', 'mine-iron'].includes(skill)) {
      if (tail) { m = /^(?:(total) )?(\d+)$/.exec(tail); if (!m) continue; params[m[1] || 'count'] = Number(m[2]); }
    } else if (skill === 'go-to') {
      if (tail) {
        m = new RegExp(`^${XYZ}$`).exec(tail);
        if (m) params = point(m);
        else if (/^p_[0-9A-Za-z_-]+$/.test(tail)) params.player = tail;
        else continue;
      } else if (phrase === 'go to') continue;
      else params.player = owner;
    } else if (skill === 'follow-friend') {
      params.player = owner;
      if (tail) { m = /^for (\d+) seconds$/.exec(tail); if (!m) continue; params.seconds = Number(m[1]); }
    } else if (['build-shelter', 'prepare-for-night'].includes(skill)) {
      if (tail) { m = new RegExp(`^at ${XYZ}$`).exec(tail); if (!m) continue; params = point(m); }
    } else if (skill === 'scout-stash') {
      m = new RegExp(`^([a-z0-9_.-]+:[a-z0-9_./-]+)(?: (\\d+))?(?: at ${XYZ})?$`).exec(tail);
      if (!m) continue;
      params = { mode: phrase === 'get it from the chest' ? 'fetch' : 'stash', item: m[1] };
      if (m[2]) params.count = Number(m[2]);
      if (m[3]) params.chest = { x: Number(m[3]), y: Number(m[4]), z: Number(m[5]) };
    } else if (skill === 'haul') {
      m = new RegExp(`^([a-z0-9_.-]+:[a-z0-9_./-]+) (\\d+) from ${XYZ} to ${XYZ}$`).exec(tail);
      if (!m) continue;
      params = { item: m[1], count: Number(m[2]), source: { x: Number(m[3]), y: Number(m[4]), z: Number(m[5]) }, destination: { x: Number(m[6]), y: Number(m[7]), z: Number(m[8]) } };
    } else if (skill === 'tech-tree') {
      params.goal = phrase.includes('wooden') ? 'wooden_pickaxe' : phrase.includes('stone') ? 'stone_pickaxe' : phrase.includes('iron') ? 'iron_pickaxe' : 'diamond_pickaxe';
      if (tail) continue;
    } else if (skill === 'craft-tools') {
      if (tail) continue;
      if (phrase === 'make a pickaxe') params.kinds = ['pickaxe'];
    } else if (skill === 'get-food') {
      params.how = phrase === 'plant seeds' ? 'sow' : phrase === 'cook the meat' ? 'cook' : 'harvest';
      if (tail) { if (!/^\d+$/.test(tail)) continue; params.count = Number(tail); }
    } else if (skill === 'mine-down-safely') {
      if (tail) { m = /^to (-?\d+)$/.exec(tail); if (!m) continue; params.y = Number(m[1]); }
    } else if (skill === 'guard-friend') {
      params.player = owner;
      if (tail) continue;
    } else if (skill === 'seal_lava') {
      params.liquid = phrase.includes('water') ? 'water' : 'lava';
      if (tail) continue;
    } else if (tail) continue;
    if ((registry || config) && !skillAvailability(skill, { registry, config, params }).supported) continue;
    try { checkTask({ id: 'recall', skill, params }); hits.push({ skill, params }); } catch { /* A malformed command must not act. */ }
  }
  const unique = new Map(hits.map(x => [JSON.stringify(x), x]));
  return unique.size === 1 ? unique.values().next().value : null;
}
