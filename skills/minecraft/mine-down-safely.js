// Adapted from coworld-minecraft/game-pack/skills/mine-down-safely.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: dig down | go underground
import { T, danger, step, progress } from './survival-toolbox.js';
export function policy(o, m) {
  if (m.a?._tag) return step(o, m.a);
  const y = T.P(o).y ?? 12;
  if (o.own.pos.y <= y) return { done: true };
  const unsafe = danger(o); if (unsafe) return { failed: unsafe };
  const stalled = progress(o, m, o.own.pos.y); if (stalled) return stalled;
  // Body-owned safe descent, never goto through terrain or invent dig_down.
  return step(o, m.a ||= {}, { kind: 'explore', goal: 'descend', y, distance: Math.min(8, o.own.pos.y - y), timeout: 60 });
}
