import triage from './skills/triage-daily-plate.mjs';
import asset from './skills/find-and-show-asset.mjs';
import watch from './skills/watch-home-entity-and-tap.mjs';
import reply from './skills/draft-reply-with-approval.mjs';
import health from './skills/check-health-and-sleep.mjs';

// Explicit, ordered phrase index; no embeddings, network, locale, or scoring.
export const index = Object.freeze([
  { name: 'watch-home-entity-and-tap', skill: watch, pattern: /\b(?:tap my wrist when|washer finishes|watch the front door|watch the garage)\b/ },
  { name: 'draft-reply-with-approval', skill: reply, pattern: /\b(?:reply to .+?(?:email|message)|draft a reply)\b/ },
  { name: 'find-and-show-asset', skill: asset, pattern: /\b(?:show|find)\b.*\b(?:photo|asset|whiteboard|picture|pdf)\b/ },
  { name: 'check-health-and-sleep', skill: health, pattern: /\b(?:how did i sleep|check my health|sleep and recovery)\b/ },
  { name: 'triage-daily-plate', skill: triage, pattern: /\b(?:what'?s on my plate(?: today)?|due today|overdue tasks)\b/ },
]);
export function recall(phrase) {
  if (typeof phrase !== 'string') return null;
  const normalized = phrase.toLowerCase().replaceAll('’', "'").replace(/\s+/g, ' ').trim();
  const entry = index.find(item => item.pattern.test(normalized));
  return entry ? { name: entry.name, skill: entry.skill } : null;
}
